use std::sync::mpsc::{Receiver, channel};

use super::*;
use crate::audio::loader::Loader;
use crate::audio::mixer::{Command, Mixer, Start};
use crate::formats::esm::soundscape::{Acoustics, Marker, Passing};
use crate::formats::esm::{EsmContents, Sound};

const TOWN: u32 = 1;
const DUNGEON: u32 = 2;
const DESERT_WORLD: u32 = 3;
const FACTION: u32 = 0xFA;

/// Une pièce de théâtre : un pupitre dont on lit les ordres, et l'instant qu'on lui décrit.
struct Stage {
    esm: EsmContents,
    conductor: Conductor,
    commands: Sender<Command>,
    orders: Receiver<Command>,
    voice: u64,
    loader: Loader,
    place: u32,
    at: f32,
    hour: f32,
    tension: Tension,
    regard: u32,
}

fn set(kind: SetKind, files: &[&str], times: [f32; 4]) -> MediaSet {
    let mut out = MediaSet { editor_id: files[0].to_string(), kind, times, enabled: 0x3f, ..Default::default() };
    for (slot, file) in out.files.iter_mut().zip(files) {
        *slot = file.to_string();
    }
    out.bounds = [100.0, 66.6, 33.3, 100.0, 66.6, 33.3];
    out.decibels = [-6.0; 6];
    out
}

impl Stage {
    fn new() -> Self {
        let mut esm = EsmContents::default();
        let scape = &mut esm.soundscape;
        let marker = |controller| Marker { form: controller, controller, position: [0.0; 3], radius: 1000.0 };
        scape.markers.insert(TOWN, vec![marker(10)]);
        scape.markers.insert(DUNGEON, vec![marker(11)]);
        let hours = Controller { day: 6.0, night: 23.9, ..Default::default() };
        scape.controllers.insert(10, Controller {
            neutral: vec![20], enemy: vec![21], battles: vec![30], faction: FACTION, ..hours.clone()
        });
        scape.controllers.insert(11, Controller { places: vec![21], ..hours });
        let layers = ["bord", "milieu", "coeur", "nuit bord", "nuit milieu", "nuit coeur"];
        scape.sets.insert(20, set(SetKind::Location, &layers, [6.0, 10.0, 9.0, 0.0]));
        scape.sets.insert(21, set(SetKind::Dungeon, &["assaut", "exploration", "menace"], [6.0, 10.0, 6.0, 0.0]));
        let mut battle = set(SetKind::Battle, &["combat"], [1.0, 3.0, 10.0, 0.0]);
        (battle.intro, battle.outro) = (100, 101);
        scape.sets.insert(30, battle);
        let mut phrase = set(SetKind::Incidental, &["phrase"], [4.0, 6.0, 16.0, 12.0]);
        (phrase.intro, phrase.outro) = (102, 103);
        scape.sets.insert(40, phrase);
        scape.acoustics.insert(50, Acoustics { region: 60, ..Default::default() });
        scape.grounds.insert((DESERT_WORLD, 0, 0), 50);
        scape.regions.insert(60, Region {
            incidental: 40, battles: vec![30], passing: vec![Passing { sound: 104, skies: 1, chance: 1 }],
            ..Default::default()
        });
        for (id, file) in [(100, "intro"), (101, "outro"), (102, "jour"), (103, "nuit")] {
            esm.sounds.insert(id, Sound { file: file.into(), attenuation: 9.0, ..Default::default() });
        }
        let mut loader = Loader::default();
        for file in layers.iter().chain(&["assaut", "exploration", "menace", "combat", "fanfare", "hymne"]) {
            loader.stock(&format!("music\\{file}"), 120.0);
        }
        for file in ["intro", "outro", "jour", "nuit"] {
            loader.stock(&format!("sound\\{file}"), 8.0);
        }
        let (commands, orders) = channel();
        Stage {
            esm, conductor: Conductor::default(), commands, orders, voice: 1, loader,
            place: TOWN, at: 0.0, hour: 12.0, tension: Tension::Calm, regard: 0,
        }
    }

    fn step(&mut self, dt: f32) {
        let regard = self.regard;
        let moment = Moment {
            esm: &self.esm,
            place: self.place,
            indoors: self.place != DESERT_WORLD,
            position: [self.at, 0.0, 0.0],
            hour: self.hour,
            part: 1,
            sky: 1,
            weather: &[],
            tension: self.tension,
            regard: &|faction| if faction == FACTION { regard } else { 0 },
            paused: false,
        };
        let mut desk = Desk {
            commands: &self.commands,
            next_voice: &mut self.voice,
            loader: &mut self.loader,
            bank: None,
            sounds: &self.esm.sounds,
        };
        self.conductor.update(&mut desk, Some(&moment), dt);
    }

    fn run(&mut self, seconds: f32) -> Vec<Command> {
        for _ in 0..(seconds * 10.0).round() as usize {
            self.step(0.1);
        }
        self.orders.try_iter().collect()
    }

    fn playing(&self) -> &str {
        self.conductor.deck.as_ref().map_or("", |deck| deck.file.trim_start_matches("music\\"))
    }
}

fn starts(orders: &[Command]) -> Vec<&Start> {
    orders.iter().filter_map(|order| if let Command::Start(start) = order { Some(&**start) } else { None }).collect()
}

fn stops(orders: &[Command]) -> Vec<(u64, f32)> {
    orders.iter().filter_map(|order| if let Command::Stop { id, fade } = order { Some((*id, *fade)) } else { None }).collect()
}

#[test]
fn a_town_changes_layer_without_losing_its_place() {
    let mut stage = Stage::new();
    stage.at = 900.0;
    let orders = stage.run(20.0);
    assert_eq!(stage.playing(), "bord");
    let first = starts(&orders)[0].id;
    assert!((starts(&orders)[0].gain - 0.501).abs() < 0.01, "moins six décibels");
    stage.at = 100.0;
    let orders = stage.run(1.0);
    assert_eq!(stage.playing(), "coeur");
    assert_eq!((starts(&orders)[0].follow, starts(&orders)[0].fade_in), (first, 9.0));
    assert_eq!(stops(&orders), [(first, 9.0)]);
    // Trois secondes plus tard on ressort : la couche tient encore trois secondes.
    stage.at = 900.0;
    assert!(stage.run(3.0).is_empty());
    stage.run(4.0);
    assert_eq!(stage.playing(), "bord");
    stage.hour = 2.0;
    let orders = stage.run(7.0);
    assert_eq!(stage.playing(), "nuit bord");
    assert_eq!(starts(&orders)[0].follow, 0, "un autre morceau, pris au début");
}

#[test]
fn a_track_overlaps_its_own_end() {
    let mut stage = Stage::new();
    stage.run(109.0);
    let orders = stage.run(2.0);
    assert_eq!(starts(&orders).len(), 1, "dix secondes avant la fin, le début se superpose");
    assert_eq!((starts(&orders)[0].follow, starts(&orders)[0].fade_in), (0, 10.0));
}

#[test]
fn a_fight_opens_loops_and_lets_the_town_return() {
    let mut stage = Stage::new();
    stage.run(5.0);
    stage.tension = Tension::Battle;
    stage.run(0.5);
    assert_eq!(stage.playing(), "coeur", "une seconde de latence");
    let orders = stage.run(1.5);
    assert_eq!(stage.playing(), "combat");
    let started = starts(&orders);
    assert_eq!(started.len(), 2, "la ponctuation et la boucle");
    assert!(started.iter().any(|s| s.looping) && started.iter().any(|s| (s.gain - 0.355).abs() < 0.01));
    stage.run(200.0);
    assert_eq!(stage.playing(), "combat", "elle tourne aussi longtemps qu'on se bat");
    stage.tension = Tension::Calm;
    stage.run(2.0);
    assert_eq!(stage.playing(), "combat", "trois secondes de calme avant de conclure");
    let orders = stage.run(2.0);
    assert_eq!(stage.playing(), "");
    assert_eq!(starts(&orders).len(), 1, "la ponctuation finale");
    assert!(stops(&orders).iter().any(|&(_, fade)| fade == 3.0));
    stage.run(8.0);
    assert_eq!(stage.playing(), "", "dix secondes pour reprendre son souffle");
    stage.run(3.0);
    assert_eq!(stage.playing(), "coeur");
}

#[test]
fn a_glance_does_not_start_the_music() {
    let mut stage = Stage::new();
    stage.run(5.0);
    stage.tension = Tension::Battle;
    stage.run(0.5);
    stage.tension = Tension::Alert;
    assert!(starts(&stage.run(5.0)).is_empty());
}

#[test]
fn a_dungeon_rises_from_exploration_to_threat_to_battle() {
    let mut stage = Stage::new();
    stage.place = DUNGEON;
    stage.run(10.0);
    assert_eq!(stage.playing(), "exploration");
    stage.tension = Tension::Alert;
    stage.run(1.0);
    assert_eq!(stage.playing(), "menace");
    stage.tension = Tension::Battle;
    stage.run(0.5);
    assert_eq!(stage.playing(), "assaut", "sans jeu de combat au repère, la couche du souterrain");
    stage.tension = Tension::Calm;
    stage.run(10.0);
    assert_eq!(stage.playing(), "exploration");
}

#[test]
fn an_angry_town_changes_its_tune() {
    let mut stage = Stage::new();
    stage.regard = 1;
    stage.run(1.0);
    assert_eq!(stage.playing(), "exploration");
    stage.regard = 0;
    stage.run(1.0);
    assert_eq!(stage.playing(), "coeur");
}

#[test]
fn the_desert_speaks_every_few_minutes_and_not_over_a_fight() {
    let mut stage = Stage::new();
    stage.place = DESERT_WORLD;
    assert!(starts(&stage.run(239.0)).is_empty(), "jamais avant quatre minutes");
    let orders = stage.run(13.0 * 60.0);
    let count = starts(&orders).len();
    assert!((1..=3).contains(&count), "{count} phrases en un quart d'heure");
    stage.tension = Tension::Battle;
    stage.run(2.0);
    assert_eq!(stage.playing(), "combat", "les jeux de la région");
}

#[test]
fn a_door_cuts_short_and_a_desert_fades() {
    let mut stage = Stage::new();
    stage.run(5.0);
    stage.place = DESERT_WORLD;
    assert_eq!(stops(&stage.run(0.5))[0].1, DOOR);
    stage.place = TOWN;
    stage.run(5.0);
    stage.at = 2000.0;
    assert_eq!(stops(&stage.run(0.5))[0].1, LEAVE);
}

#[test]
fn a_script_takes_over_then_gives_back() {
    let mut stage = Stage::new();
    let tune = |file: &str, decibels| MusicTrack { file: file.into(), decibels };
    stage.conductor.set_catalogue(&HashMap::from([(7, tune("fanfare", -6.0)), (8, tune("hymne", 6.0))]));
    stage.run(5.0);
    stage.conductor.play_script(7);
    stage.run(2.0);
    assert_eq!(stage.playing(), "fanfare");
    stage.run(120.0);
    assert_eq!(stage.playing(), "coeur", "joué une fois");
    stage.conductor.play_script(8);
    stage.run(400.0);
    assert_eq!(stage.playing(), "hymne", "un signe positif : en boucle");
    stage.conductor.play_script(9);
    stage.run(1.0);
    assert_eq!(stage.playing(), "coeur", "un record sans fichier rend la main");
    stage.conductor.play_script(8);
    stage.run(1.0);
    stage.place = DUNGEON;
    stage.run(1.0);
    assert_eq!(stage.playing(), "exploration", "sortir y met fin");
}

#[test]
fn a_missing_file_leaves_silence_and_no_panic() {
    let mut stage = Stage::new();
    for set in stage.esm.soundscape.sets.values_mut() {
        set.files = std::array::from_fn(|i| format!("absent{i}"));
        (set.intro, set.outro) = (999, 999);
    }
    stage.conductor.play_title("rien.mp3");
    stage.tension = Tension::Battle;
    assert!(starts(&stage.run(20.0)).is_empty());
    stage.tension = Tension::Calm;
    assert!(starts(&stage.run(20.0)).is_empty());
    let empty = std::mem::take(&mut stage.esm.soundscape);
    assert!(!empty.sets.is_empty());
    assert!(stage.run(20.0).is_empty());
}

#[test]
fn the_radio_silences_everything() {
    let mut stage = Stage::new();
    stage.run(5.0);
    stage.conductor.interrupt(&stage.commands.clone());
    assert_eq!(stops(&stage.orders.try_iter().collect::<Vec<_>>()).len(), 1);
    assert_eq!(stage.playing(), "");
}

/// Mélangé hors ligne : passer d'une couche à l'autre ne crée ni trou ni bosse.
#[test]
fn a_layer_change_keeps_the_sound_steady() {
    let mut stage = Stage::new();
    let mut mixer = Mixer::new(8000);
    let mut heard = Vec::new();
    for step in 0..400 {
        stage.at = if step < 200 { 100.0 } else { 900.0 };
        stage.step(0.1);
        stage.orders.try_iter().for_each(|order| mixer.apply(order));
        let mut out = vec![0.0; 1600];
        mixer.render(&mut out);
        heard.push(out.iter().fold(0.0f32, |top, v| top.max(v.abs())));
    }
    let steady = heard[150];
    assert!(steady > 0.01);
    assert!(heard[150..].iter().all(|v| (v - steady).abs() < steady * 0.05), "{:?}", &heard[195..300]);
}
