//! Réglages du joueur, conservés pendant le passage du menu principal à la pause.

use crate::audio::settings::Volumes;

#[derive(Default)]
pub struct Options {
    pub volumes: Volumes,
}
