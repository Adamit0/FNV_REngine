//! La mort du joueur : le corps tombe, la caméra tourne autour de lui, puis la partie reprend à
//! la dernière sauvegarde.
//!
//! C'est le déroulé du jeu d'origine. Ses PV à zéro, le joueur perd la main ; la vue passe
//! derrière lui et s'en écarte lentement pendant `fPlayerDeathReloadTime` secondes, après quoi
//! le moteur recharge la sauvegarde la plus récente. Sans sauvegarde, on revient au menu
//! principal : il n'y a nulle part où reprendre.
//!
//! Peu importe ce qui a tué le joueur : la mort se constate ici, à chaque image, d'après ses PV.
//! Un gecko, une chute ou un script qui les met à zéro mènent au même endroit.

use crate::game::player::Mode;
use crate::App;

/// Temps du corps pour s'effondrer, en secondes. Un peu plus que les 0,6 s d'un habitant : la
/// caméra est sur lui, et une chute trop sèche se lit comme une coupure.
const FALL: f32 = 1.0;
/// Le délai avant le rechargement quand le plugin ne le fixe pas. `FalloutNV.esm` ne redéfinit
/// pas `fPlayerDeathReloadTime` : c'est la valeur du moteur d'origine qui s'applique.
const RELOAD: f32 = 15.0;
/// Vitesse à laquelle la caméra tourne autour du corps, en radians par seconde : un quart de
/// tour sur toute l'attente.
const SPIN: f32 = std::f32::consts::FRAC_PI_2 / RELOAD;
/// Inclinaison finale de la caméra, en degrés : elle finit par regarder le corps de haut.
const LOOK_DOWN: f32 = -40.0;

/// Un joueur mort, et ce qu'il faut rendre s'il revient à la vie sans rechargement (console).
pub(crate) struct Death {
    /// Secondes depuis la mort.
    since: f32,
    /// Là où le corps regardait en tombant, en radians : il ne tourne plus.
    body: f32,
    /// La caméra au moment de la mort.
    pitch: f32,
    /// La vue d'avant, que la mort a basculée à la troisième personne.
    third_person: bool,
    orbit: f32,
    /// Le rechargement est demandé : ne pas le redemander à chaque image.
    reloading: bool,
}

impl App {
    /// Le joueur peut-il agir : ni au lit, ni privé de ses commandes par un script, ni mort,
    /// ni en train de jouer ses attaques du V.A.T.S.
    pub(crate) fn in_control(&self) -> bool {
        self.controls_allowed && self.wake.is_none() && self.death.is_none() && self.playback.is_none()
    }

    /// Une image de la mort du joueur : la constater, la jouer, puis recharger.
    pub(crate) fn tick_death(&mut self, dt: f32) {
        let alive = self.character.health > 0.0 || self.character.max_health <= 0.0;
        let on_foot = self.player.mode == Mode::FirstPerson && self.wake.is_none();
        match self.death.as_mut() {
            None if alive || !on_foot || !self.world_loaded => return,
            None => return self.die(),
            // Rendu à la vie par la console, ou par une sauvegarde rechargée : tout reprend.
            Some(_) if alive || !on_foot => return self.revive(),
            Some(death) => death.since += dt,
        }
        let Some(death) = self.death.as_ref() else { return };
        let (since, body, pitch) = (death.since, death.body, death.pitch);
        self.avatar.fall(since / FALL);
        // La caméra tourne autour du corps, qui ne bouge plus. `orbit` est l'écart entre le
        // regard de la caméra et celui du corps, que la vue à la troisième personne respecte.
        self.orbit = since * SPIN;
        let eased = (since / RELOAD).clamp(0.0, 1.0);
        let pitch = pitch + (LOOK_DOWN - pitch) * (1.0 - (1.0 - eased).powi(2));
        if let Some(renderer) = self.renderer.as_mut() {
            let position = renderer.camera().position;
            renderer.set_camera_pose(position, (body + self.orbit).to_degrees(), pitch);
        }
        let Some(death) = self.death.as_mut() else { return };
        let reload = self.scene.contents.setting("fPlayerDeathReloadTime", RELOAD);
        if since < reload || std::mem::replace(&mut death.reloading, true) {
            return;
        }
        self.check_saves();
        if self.menu.has_saves {
            self.continue_game();
        }
        // Pas de sauvegarde, ou une sauvegarde illisible : l'écran de chargement n'est pas venu.
        if self.menu.screen != crate::game::menu::Screen::Loading {
            self.main_menu();
        }
    }

    /// Les PV viennent de tomber à zéro.
    fn die(&mut self) {
        println!("[Combat] Vous êtes mort.");
        self.audio.play_death();
        let player = self.scene.machine.player_form();
        for (fighter, aimed) in self.scene.machine.fighters() {
            if aimed == player {
                self.scene.machine.stop_combat(fighter);
                self.calm(fighter);
            }
        }
        self.trigger = crate::arms::Trigger::default();
        self.drop_guard();
        let (yaw, pitch) = self.renderer.as_ref().map_or((0.0, 0.0), |r| (r.camera().yaw, r.camera().pitch));
        self.death = Some(Death {
            since: 0.0,
            body: yaw - self.orbit,
            pitch: pitch.to_degrees(),
            third_person: self.third_person,
            orbit: self.orbit,
            reloading: false,
        });
        self.third_person = true;
        self.orbit = 0.0;
        self.apply_script_effects();
    }

    /// Le joueur a retrouvé des PV : il se relève, avec la vue qu'il avait.
    fn revive(&mut self) {
        let Some(death) = self.death.take() else { return };
        self.third_person = death.third_person;
        self.orbit = death.orbit;
        self.avatar.fall(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_turns_a_quarter_while_waiting() {
        assert!((SPIN * RELOAD - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    }

    #[test]
    fn the_body_lies_down_well_before_the_reload() {
        assert!(FALL < RELOAD / 10.0);
    }
}
