//! Le pupitre : ce que la musique et les ambiances emploient pour se faire entendre.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::Sender;

use super::bank::SoundBank;
use super::decode::Clip;
use super::loader::{Fetch, Loader};
use super::mixer::{Bus, Command, Falloff, Start};
use crate::formats::esm::{EsmContents, Sound};

/// Où en est la partie du côté du danger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tension {
    #[default]
    Calm,
    /// Un ennemi est tout près, ou cherche le joueur.
    Alert,
    Battle,
}

/// Ce que la musique et les ambiances doivent savoir de l'instant.
pub struct Moment<'a> {
    pub esm: &'a EsmContents,
    /// La pièce, ou le monde.
    pub place: u32,
    pub indoors: bool,
    pub position: [f32; 3],
    pub hour: f32,
    /// 0 l'aube, 1 le jour, 2 le crépuscule, 3 la nuit.
    pub part: usize,
    /// Les bits de la météo (`WTHR.DATA[11]`), et ce qu'elle fait entendre.
    pub sky: u8,
    pub weather: &'a [u32],
    pub tension: Tension,
    /// Ce qu'une faction pense du joueur : 0 neutre, 1 ennemie, 2 alliée, 3 amie.
    pub regard: &'a dyn Fn(u32) -> u32,
    /// Un menu est ouvert : les bruits de passage attendent.
    pub paused: bool,
}

pub struct Desk<'a> {
    pub commands: &'a Sender<Command>,
    pub next_voice: &'a mut u64,
    pub loader: &'a mut Loader,
    pub bank: Option<&'a mut SoundBank>,
    pub sounds: &'a HashMap<u32, Sound>,
}

/// Comment lancer une voix.
pub struct Play {
    pub bus: Bus,
    pub gain: f32,
    pub looping: bool,
    pub fade_in: f32,
    /// La voix dont reprendre la position, ou zéro.
    pub follow: u64,
}

impl Desk<'_> {
    pub fn start(&mut self, clip: Arc<Clip>, play: Play, spot: Option<([f32; 3], Falloff)>) -> u64 {
        let id = *self.next_voice;
        *self.next_voice += 1;
        let start = Start {
            id,
            clip,
            position: spot.map_or([0.0; 3], |(position, _)| position),
            falloff: spot.map(|(_, falloff)| falloff),
            gain: play.gain,
            pitch: 1.0,
            looping: play.looping,
            fade_in: play.fade_in,
            bus: play.bus,
            follow: play.follow,
        };
        let _ = self.commands.send(Command::Start(Box::new(start)));
        id
    }

    pub fn stop(&mut self, id: u64, fade: f32) {
        if id != 0 {
            let _ = self.commands.send(Command::Stop { id, fade });
        }
    }

    /// Tire un fichier d'un record `SOUN`. Vide s'il n'en a aucun.
    pub fn variant(&mut self, sound: u32) -> Option<String> {
        let record = self.sounds.get(&sound)?;
        match self.bank.as_mut() {
            Some(bank) => {
                let pick = bank.random().next_u64() as usize;
                let paths = bank.variants_of(sound, record);
                (!paths.is_empty()).then(|| paths[pick % paths.len()].clone())
            }
            None => Some(format!("sound\\{}", record.file)),
        }
    }
}

/// Un son bref en cours de lecture sur le disque, qui partira dès qu'il sera prêt.
struct Waiting {
    path: String,
    sound: u32,
    bus: Bus,
    spot: Option<[f32; 3]>,
    age: f32,
}

/// Les sons lancés une fois, décodés hors du fil du jeu.
#[derive(Default)]
pub struct Stings {
    waiting: Vec<Waiting>,
    /// Ceux qui jouent, et le temps qu'il leur reste.
    playing: Vec<(u64, f32)>,
}

impl Stings {
    /// `spot` place le son dans le monde ; sans lui, ou si le record est plat, il sort des deux côtés.
    pub fn cue(&mut self, desk: &mut Desk, sound: u32, bus: Bus, spot: Option<[f32; 3]>) {
        if let Some(path) = desk.variant(sound) {
            self.waiting.push(Waiting { path, sound, bus, spot, age: 0.0 });
        }
    }

    pub fn update(&mut self, desk: &mut Desk, dt: f32) {
        self.playing.retain_mut(|(_, left)| {
            *left -= dt;
            *left > 0.0
        });
        let playing = &mut self.playing;
        self.waiting.retain_mut(|wait| {
            wait.age += dt;
            match desk.loader.fetch(&wait.path) {
                // Une ponctuation en retard tombe à côté : mieux vaut rien.
                Fetch::Waiting => wait.age < 5.0,
                Fetch::Missing => false,
                Fetch::Ready(clip) => {
                    let Some(sound) = desk.sounds.get(&wait.sound) else { return false };
                    let seconds = clip.seconds();
                    let spot = wait.spot.filter(|_| !sound.flat()).map(|at| (at, Falloff::of(sound)));
                    let gain = if spot.is_some() { 1.0 } else { sound.fixed_gain() };
                    let play = Play { bus: wait.bus, gain, looping: false, fade_in: 0.0, follow: 0 };
                    playing.push((desk.start(clip, play, spot), seconds));
                    false
                }
            }
        });
    }

    pub fn count(&self) -> usize {
        self.waiting.len() + self.playing.len()
    }

    pub fn voices(&self) -> Vec<u64> {
        self.playing.iter().map(|&(id, _)| id).collect()
    }

    pub fn stop(&mut self, desk: &mut Desk, fade: f32) {
        self.waiting.clear();
        for (id, _) in self.playing.drain(..) {
            desk.stop(id, fade);
        }
    }
}
