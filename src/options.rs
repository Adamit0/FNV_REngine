//! Enregistrement des réglages du menu avant la fermeture de la fenêtre.

use crate::App;

impl App {
    pub(crate) fn save_options(&mut self) {
        if let Err(e) = self.menu.options.volumes.save() {
            let message = format!("Enregistrement des volumes impossible ({e}).");
            eprintln!("[Options] {message}");
            self.console.print(message);
        }
    }
}
