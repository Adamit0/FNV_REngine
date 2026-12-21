//! La musique : quoi jouer, quand, et le silence entre deux morceaux.
//!
//! Le jeu ne range pas sa musique dans le plugin mais dans l'arborescence de `Music\`, et les noms
//! de dossiers *sont* la logique : `LOC\DesertExploration` pour l'errance dans le Mojave,
//! `LOC\Freeside`, `LOC\HooverDam`, `LOC\CaesarsLegion`… Chacun contient le même jeu de six
//! morceaux — `Day` et `Night`, chacun en `1Low`, `2Mid`, `3High` — ce qui donne d'un coup le
//! cycle jour/nuit et trois degrés d'intensité, sans qu'aucun record n'ait à le dire.
//!
//! Le silence compte autant que la musique. Le jeu d'origine laisse plusieurs minutes de désert
//! nu entre deux morceaux ; enchaîner sans répit donnerait une bande-son de film là où le Mojave
//! doit surtout s'entendre respirer.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::formats::esm::MusicTrack;
use crate::vfs::VirtualFileSystem;

use super::bank::Rng;
use super::decode::{self, Clip};
use super::mixer::{Bus, Command, Start};

/// Silence entre deux morceaux, en secondes : de deux à cinq minutes.
const QUIET: (f32, f32) = (120.0, 300.0);
/// Durée du fondu d'entrée et de sortie d'un morceau.
const FADE: f32 = 4.0;
/// Dossier d'errance par défaut : le Mojave à ciel ouvert.
const WANDERING: &str = "desertexploration";

/// Le juke-box.
#[derive(Default)]
pub struct Jukebox {
    vfs: Option<Arc<VirtualFileSystem>>,
    /// Morceaux de chaque lieu, en minuscules : `"desertexploration"` -> ses six fichiers.
    places: HashMap<String, Vec<String>>,
    /// Pistes nommées par le plugin (`MUSC`), gardées pour les moments scriptés.
    catalogue: HashMap<u32, MusicTrack>,
    /// Lieu courant, tel que le jeu le désigne.
    place: String,
    /// Heure de jeu, qui choisit entre les morceaux de jour et ceux de nuit.
    hour: f32,

    /// Décodage en cours, sur un fil à part : une musique de quatre minutes met une seconde à se
    /// décoder, et la faire sur le fil du jeu se verrait comme une image figée.
    loading: Option<Receiver<Option<Arc<Clip>>>>,
    voice: u64,
    /// Secondes restantes avant la fin du morceau en cours.
    playing: f32,
    /// Secondes de silence restantes avant d'en choisir un autre.
    quiet: f32,
    /// Le morceau en cours tourne en boucle : le thème du menu, et lui seul.
    looping: bool,
    rng: Rng,
}

impl Jukebox {
    /// Indexe l'arborescence musicale du jeu.
    pub fn mount(&mut self, vfs: &Arc<VirtualFileSystem>) {
        let folders = vfs.folder_index(&["music"]);
        for (folder, files) in folders {
            // `music\loc\desertexploration\` -> `desertexploration`
            let name = folder.trim_end_matches('\\').rsplit('\\').next().unwrap_or_default();
            if !name.is_empty() && !files.is_empty() {
                self.places.insert(name.to_string(), files);
            }
        }
        self.vfs = Some(vfs.clone());
        self.place = WANDERING.to_string();
        self.rng = Rng::new(0x4D55_5349);
        // Un premier morceau tout de suite après le chargement : c'est ce que fait le jeu quand
        // on sort de l'abri de Doc Mitchell.
        self.quiet = 5.0;
        println!("[Audio] Musique : {} lieu(x) indexé(s).", self.places.len());
    }

    pub fn set_catalogue(&mut self, tracks: &HashMap<u32, MusicTrack>) {
        self.catalogue = tracks.clone();
    }

    pub fn set_hour(&mut self, hour: f32) {
        self.hour = hour;
    }

    /// Tout arrêter : au retour au menu, ou avant de recharger une zone.
    pub fn reset(&mut self) {
        self.loading = None;
        self.voice = 0;
        self.playing = 0.0;
        self.looping = false;
        self.quiet = QUIET.0;
    }

    pub(super) fn interrupt(&mut self, commands: &Sender<Command>) {
        if self.voice != 0 {
            let _ = commands.send(Command::Stop { id: self.voice, fade: 0.25 });
        }
        // Oublier aussi un décodage en cours, sinon il se lancerait par-dessus la radio.
        self.reset();
    }

    /// Joue un morceau désigné par son chemin, en boucle, tout de suite.
    ///
    /// C'est ainsi que le thème du menu principal se lance : contrairement aux musiques
    /// d'errance, il n'est nommé par aucun record `MUSC` — le jeu d'origine le charge depuis la
    /// description XML de son interface.
    pub fn play_now(&mut self, path: &str, looping: bool) {
        let Some(vfs) = self.vfs.clone() else { return };
        let path = path.to_lowercase().replace('/', "\\");
        if !vfs.exists(&path) {
            eprintln!("[Audio] Morceau introuvable : {path}");
            return;
        }
        println!("[Audio] Musique : {path}");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let clip = vfs.read(&path).ok().and_then(|bytes| decode::decode(&bytes));
            let _ = tx.send(clip);
        });
        self.loading = Some(rx);
        self.looping = looping;
        self.playing = 0.0;
        self.quiet = f32::INFINITY; // rien d'autre ne doit démarrer par-dessus
    }

    pub fn update(&mut self, dt: f32, commands: &Sender<Command>, next_voice: &mut u64) {
        // Un décodage terminé : on lance le morceau.
        if let Some(rx) = &self.loading {
            if let Ok(clip) = rx.try_recv() {
                self.loading = None;
                match clip {
                    Some(clip) => {
                        self.playing = if self.looping { f32::INFINITY } else { clip.seconds() };
                        self.voice = *next_voice;
                        *next_voice += 1;
                        let start = Start {
                            id: self.voice,
                            clip,
                            position: [0.0; 3],
                            falloff: None,
                            gain: 1.0,
                            pitch: 1.0,
                            looping: self.looping,
                            fade_in: FADE,
                            bus: Bus::Music,
                        };
                        let _ = commands.send(Command::Start(Box::new(start)));
                    }
                    // Illisible : on réessaiera au prochain tour plutôt que de rester muet.
                    None => self.quiet = 20.0,
                }
            }
            return;
        }

        if self.playing > 0.0 {
            self.playing -= dt;
            if self.playing <= 0.0 {
                self.voice = 0;
                self.quiet = QUIET.0 + self.rng.unit() * (QUIET.1 - QUIET.0);
            }
            return;
        }

        self.quiet -= dt;
        if self.quiet <= 0.0 {
            self.pick();
        }
    }

    /// Choisit un morceau du lieu courant, à l'heure qu'il est, et lance son décodage.
    fn pick(&mut self) {
        self.quiet = 30.0; // en cas d'échec, on ne réessaie pas à chaque image
        let Some(vfs) = self.vfs.clone() else { return };
        let Some(files) = self.places.get(&self.place) else { return };

        // Les fichiers portent `_Day_` ou `_Night_` dans leur nom ; le jour va de 6 h à 20 h.
        let night = !(6.0..20.0).contains(&self.hour);
        let wanted = if night { "night" } else { "day" };
        let matching: Vec<&String> = files.iter().filter(|f| f.contains(wanted)).collect();
        // Les dossiers d'errance qui ne font pas la distinction gardent tous leurs morceaux.
        let choices: Vec<&String> =
            if matching.is_empty() { files.iter().collect() } else { matching };
        let Some(&path) = self.rng.pick(&choices) else { return };

        let path = path.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let clip = vfs.read(&path).ok().and_then(|bytes| decode::decode(&bytes));
            let _ = tx.send(clip);
        });
        self.loading = Some(rx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jukebox() -> Jukebox {
        let mut box_ = Jukebox { rng: Rng::new(7), ..Default::default() };
        box_.places.insert(
            "desertexploration".into(),
            vec![
                "music\\loc\\desertexploration\\mus_loc_desert_day_1low.mp3".into(),
                "music\\loc\\desertexploration\\mus_loc_desert_night_1low.mp3".into(),
            ],
        );
        box_.place = "desertexploration".into();
        box_
    }

    /// Sans archives montées, le juke-box doit se taire sans jamais paniquer — et ne pas
    /// réessayer à chaque image.
    #[test]
    fn a_jukebox_without_archives_stays_quiet() {
        let (tx, _rx) = channel();
        let mut box_ = jukebox();
        let mut voice = 1;
        box_.quiet = 0.5;
        box_.update(1.0, &tx, &mut voice);
        assert!(box_.loading.is_none(), "rien à charger sans VFS");
        assert!(box_.quiet > 1.0, "le prochain essai doit être repoussé, pas immédiat");
    }

    /// L'heure choisit entre les morceaux de jour et ceux de nuit.
    #[test]
    fn the_clock_picks_the_day_or_night_take() {
        let night = |hour: f32| {
            let mut box_ = jukebox();
            box_.set_hour(hour);
            !(6.0..20.0).contains(&box_.hour)
        };
        assert!(!night(12.0), "midi est du jour");
        assert!(night(23.0) && night(3.0), "la nuit s'étend de part et d'autre de minuit");
    }

    /// Le silence entre deux morceaux doit durer, sinon la bande-son devient continue.
    #[test]
    fn silence_stretches_between_tracks() {
        let (tx, _rx) = channel();
        let mut box_ = jukebox();
        let mut voice = 1;
        box_.playing = 1.0;
        box_.update(2.0, &tx, &mut voice);
        assert!(box_.quiet >= QUIET.0, "silence de {} s seulement", box_.quiet);
    }
}
