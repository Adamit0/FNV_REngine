//! Toute la chaîne sur les vraies données, sans carte son : du lieu au signal mélangé.

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use super::desk::{Moment, Tension};
use super::loader::{Fetch, Loader};
use super::mixer::{Command, Mixer};
use super::{Audio, SoundData};
use crate::formats::esm::EsmContents;
use crate::formats::esm::load_order::LoadOrder;
use crate::formats::esm::soundscape::SetKind;
use crate::vfs::{VirtualFileSystem, installed_data};

struct Visit {
    esm: EsmContents,
    audio: Audio,
    orders: Receiver<Command>,
    mixer: Mixer,
}

impl Visit {
    fn new() -> Self {
        let data = installed_data();
        let esm = LoadOrder::find(&data, "FalloutNV.esm", true).load(None).unwrap();
        let (mut audio, orders) = Audio::test_output();
        audio.mount(Arc::new(VirtualFileSystem::mount(&data).unwrap()));
        audio.set_catalogue(SoundData::from_esm(&esm));
        Self { esm, audio, orders, mixer: Mixer::new(48_000) }
    }

    /// Reste là `seconds` secondes de jeu. Rend la plus forte amplitude de la dernière.
    fn stay(&mut self, place: u32, indoors: bool, at: [f32; 3], hour: f32, tension: Tension, seconds: usize) -> f32 {
        let mut peak = 0.0f32;
        for step in 0..seconds * 10 {
            let moment = Moment {
                esm: &self.esm,
                place,
                indoors,
                position: at,
                hour,
                part: if (6.0..20.0).contains(&hour) { 1 } else { 3 },
                sky: 1,
                weather: &[],
                tension,
                regard: &|_| 0,
                paused: false,
            };
            self.audio.accompany(Some(&moment), false, 0.1);
            // Une seconde de la visite ne prend que quelques millisecondes.
            // Laisser finir les décodages demandés avant d'avancer l'horloge.
            self.audio.loader.wait_for_tracks();
            self.orders.try_iter().for_each(|order| self.mixer.apply(order));
            let mut out = vec![0.0; 9600];
            self.mixer.render(&mut out);
            if step >= (seconds - 1) * 10 {
                peak = out.iter().fold(peak, |top, v| top.max(v.abs()));
            }
        }
        println!("{peak:.3} {:?}", self.audio.report());
        peak
    }
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_places_have_their_music() {
    let mut visit = Visit::new();
    let mojave = visit.esm.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
    let room = |name: &str| visit.esm.forms_by_name[name];
    let doc = room("gsdocmitchellhouse");
    let goodsprings = [-70848.0, 3429.0, 8300.0];
    let says = |visit: &Visit, what: &str| {
        let report = visit.audio.report().join(" ").to_lowercase();
        assert!(report.contains(what), "{what} : {report}");
    };
    assert!(visit.stay(mojave, false, goodsprings, 12.0, Tension::Calm, 12) > 0.005);
    says(&visit, "music\\loc\\desertexploration\\mus_loc_desexpl_day_3high.mp3");
    assert!(visit.stay(mojave, false, goodsprings, 12.0, Tension::Battle, 8) > 0.005);
    says(&visit, "music\\bttl\\");
    visit.stay(mojave, false, goodsprings, 12.0, Tension::Calm, 20);
    says(&visit, "desertexploration");
    // Le pas de sa porte. La ville est neutre : l'air des ruines.
    assert!(visit.stay(doc, true, [2430.0, 1536.0, 7360.0], 12.0, Tension::Calm, 8) > 0.005);
    says(&visit, "musctrldocmitchell");
    says(&visit, "music\\loc\\");
    // Loin de tout : pas de musique, mais le fond du désert.
    assert!(visit.stay(mojave, false, [-104448.0, 60000.0, 8000.0], 12.0, Tension::Calm, 15) > 0.0005);
    says(&visit, "rien");
    says(&visit, "1 fond");
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_sets_name_real_files() {
    let data = installed_data();
    let esm = LoadOrder::find(&data, "FalloutNV.esm", true).load(None).unwrap();
    let vfs = Arc::new(VirtualFileSystem::mount(&data).unwrap());
    let (mut files, mut missing) = (0, Vec::new());
    for set in esm.soundscape.sets.values() {
        for file in set.files.iter().filter(|file| !file.is_empty()) {
            files += 1;
            if !vfs.exists(&format!("music\\{file}")) {
                missing.push(format!("{} : {file}", set.editor_id));
            }
        }
    }
    println!("{files} fichiers nommés, {} absents : {missing:?}", missing.len());
    assert!(files > 300 && missing.len() * 20 < files);

    // Les couches d'un même lieu ont la même durée : c'est ce qui permet de les enchaîner.
    let mut loader = Loader::default();
    loader.mount(vfs);
    let town = esm.soundscape.sets.values().find(|s| s.editor_id == "musSetLOCDesExplBothABC").unwrap();
    assert_eq!(town.kind, SetKind::Location);
    let mut length = |file: &str| loop {
        match loader.fetch(&format!("music\\{file}")) {
            Fetch::Ready(clip) => return clip.seconds(),
            Fetch::Missing => panic!("{file}"),
            Fetch::Waiting => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    };
    let lengths: Vec<f32> = town.files.iter().map(|file| length(file)).collect();
    println!("{lengths:?}");
    assert!(lengths[..3].iter().all(|l| (l - lengths[0]).abs() < 0.1), "{lengths:?}");
}

/// Où l'on n'entendrait rien en se battant, sans le repli sur les jeux du désert.
#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_rooms_mostly_have_a_marker() {
    let esm = LoadOrder::find(&installed_data(), "FalloutNV.esm", true).load(None).unwrap();
    let scape = &esm.soundscape;
    let with = |f: &dyn Fn(u32) -> bool| esm.interiors.keys().filter(|&&cell| f(cell)).count();
    let marked = with(&|cell| scape.markers.contains_key(&cell));
    let silent = with(&|cell| {
        !scape.markers.get(&cell).is_some_and(|list| {
            list.iter().any(|m| scape.controllers.get(&m.controller).is_some_and(|c| !c.battles.is_empty()))
        })
    });
    let beds = with(&|cell| scape.acoustics_at(cell, true, [0.0; 3]).is_some());
    println!("{} pièces : {marked} avec repère, {silent} sans jeu de combat, {beds} avec fond", esm.interiors.len());
    assert!(marked > 300 && beds > 400);
}

/// Chaque matière a ses pas, et chaque son d'interface qu'on appelle existe et s'entend loin de l'origine.
#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_steps_and_cues_exist() {
    let mut visit = Visit::new();
    for matter in 0..20 {
        let name = crate::formats::esm::havok_material::name(matter);
        for gait in ["Walk", "Run", "Sneak", "Land"] {
            let sound = visit.audio.step_sound(name, gait, true).expect(name);
            let record = visit.esm.sounds_by_name.iter().find(|(_, form)| **form == sound).unwrap().0;
            let family = &name.to_lowercase()[..4];
            assert!(record.starts_with(&format!("fst{family}")), "{matter} {name} {gait} : {record}");
        }
    }
    for name in [
        "UIPopUpQuestNew", "UIPopUpQuestComplete", "UIQuestUpdate", "UIPopUpExperienceUp", "UIPopUpMapMarkerAdded",
        "UIPipBoyAccessUp", "UIPipBoyAccessDown", "UIHealthChemsWearOff", "UIRadioSignalLost", "UIActivateNothing",
        "UIPipBoyTab", "UIMenuOK",
    ] {
        visit.audio.play_interface(name);
        let starts: Vec<_> = visit.orders.try_iter().collect();
        let [Command::Start(start)] = &starts[..] else { panic!("{name} : {starts:?}") };
        println!("{name} : gain {:.2}, {:.1} s", start.gain, start.clip.seconds());
        assert!(start.falloff.is_none() && start.gain > 0.01, "{name}");
    }
}
