//! Entrées de StartMenu. Les options ont la priorité sur les raccourcis de pause.

use crate::game::menu::options::Input;
use crate::{App, KeyCode, Screen};

impl App {
    /// Même accès aux rubriques par `--menu`, en fenêtre et en capture.
    pub(crate) fn open_requested_screen(&mut self, screen: Screen) {
        self.menu.go_to(screen);
        if let Some(section) = self.opts.section
            && (!self.menu.has_options() || !self.menu.options.open(section))
        {
            eprintln!("[Options] Rubrique indisponible dans le XML de StartMenu.");
        }
    }

    pub(crate) fn save_options(&mut self) {
        let options = &mut self.menu.options;
        for (name, result) in [
            ("des volumes", options.volumes.save()),
            ("des commandes", options.controls.save()),
            ("de l’affichage", options.display.save()),
        ] {
            if let Err(e) = result {
                let message = format!("Enregistrement {name} impossible ({e}).");
                eprintln!("[Options] {message}");
                self.console.print(message);
            }
        }
    }

    pub(crate) fn option_input(&mut self, input: Input) {
        let options = &mut self.menu.options;
        let previous = options.volumes.current;
        let mouse = options.controls.current;
        let display = options.display.current;
        let editing = options.editing();
        options.input(input);
        let changed = options.volumes.current != previous;
        if changed {
            self.audio.set_levels(options.volumes.current);
        }
        if options.display.current.vsync != display.vsync
            && let Some(renderer) = self.renderer.as_mut()
        {
            renderer.set_vsync(options.display.current.vsync);
        }
        if changed || options.controls.current != mouse || options.display.current != display {
            self.audio.play_interface("uimenuprevnext");
        }
        if editing && !options.editing() {
            self.save_options();
        }
        match input {
            Input::Back => self.audio.play_interface("uimenucancel"),
            Input::Select if !editing => self.audio.play_interface("uimenuok"),
            Input::Move(_) => self.audio.play_interface("uimenufocus"),
            _ => {}
        }
    }

    pub(crate) fn option_key(&mut self, code: KeyCode, repeat: bool) {
        let input = match code {
            KeyCode::ArrowUp | KeyCode::KeyW => Input::Move(-1),
            KeyCode::ArrowDown | KeyCode::KeyS => Input::Move(1),
            KeyCode::ArrowLeft | KeyCode::KeyA => Input::Adjust(-1),
            KeyCode::ArrowRight | KeyCode::KeyD => Input::Adjust(1),
            _ if repeat => return,
            KeyCode::Escape | KeyCode::Tab => Input::Back,
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => Input::Select,
            KeyCode::KeyR => Input::Defaults,
            KeyCode::F2 => return self.screenshot(),
            _ => return,
        };
        self.option_input(input);
    }
}
