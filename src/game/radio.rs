//! La radio est un dialogue entre l'émetteur et le joueur. Le même sujet RadioHello
//! dessert toutes les stations. La quête de chaque réplique détermine à qui elle
//! appartient et son script mémorise, entre autres, les derniers morceaux joués.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Weak, mpsc::{Receiver, TryRecvError, channel}};

use crate::audio::{Audio, bank::{Rng, re_extend}, decode::{self, Clip}};
use crate::formats::esm::{EsmContents, Info, dialogue::{info_flags, topic_kind}, radio::Station};
use crate::vfs::VirtualFileSystem;

use super::{dialogue, script::Machine};

struct Segment {
    id: u32,
    song: u32,
    files: VecDeque<Line>,
}

struct Line {
    file: Option<String>,
    subtitle: String,
}

struct Guide<'a> {
    esm: &'a EsmContents,
    station: &'a Station,
    vfs: &'a VirtualFileSystem,
    last_song: u32,
}

impl Guide<'_> {
    fn eligible(&self, machine: &mut Machine, id: u32, info: &Info) -> bool {
        self.station.quests.contains(&info.quest)
            && machine.quest_running(info.quest)
            && (!info.has(info_flags::SAY_ONCE) || !machine.said(id))
            && machine.holds(&info.conditions, self.station.form, machine.player_form())
    }

    fn files(&self, id: u32, info: &Info) -> Option<VecDeque<Line>> {
        let mut files = VecDeque::new();
        for line in &info.responses {
            let item = if line.sound != 0 {
                let sound = self.esm.sounds.get(&line.sound)?;
                let path = format!("sound\\{}", sound.file.trim_start_matches('\\'));
                let path = if self.vfs.exists(&path) { path } else { re_extend(self.vfs, &path)? };
                Line { file: Some(path), subtitle: String::new() }
            } else {
                let voice = if info.speaker != 0 {
                    self.esm.resolved_actor(info.speaker).map_or(0, |a| a.voice)
                } else {
                    self.station.voice
                };
                let file = dialogue::voice_path(self.esm, voice, id, line.number)
                    .filter(|p| self.vfs.exists(p));
                if file.is_none() && line.text.trim().is_empty() {
                    return None;
                }
                Line { file, subtitle: line.text.clone() }
            };
            files.push_back(item);
        }
        (!files.is_empty()).then_some(files)
    }

    /// Suivre les liens des enregistrements absents sans exécuter leurs scripts. Un sujet
    /// déjà examiné ne l'est plus, même si les relais forment un cycle.
    fn next(&self, machine: &mut Machine, rng: &mut Rng, previous: Option<u32>, failed: &HashSet<u32>)
        -> Option<Segment>
    {
        let hello = *self.esm.forms_by_name.get("radiohello")?;
        let mut queue = VecDeque::new();
        if let Some(info) = previous.and_then(|id| self.esm.infos.get(&id)) {
            queue.extend(info.choices.iter().copied());
        }
        let mut seen = HashSet::new();
        loop {
            let topic = queue.pop_front().or_else(|| (!seen.contains(&hello)).then_some(hello))?;
            if !seen.insert(topic) {
                continue;
            }
            let Some(topic) = self.esm.topics.get(&topic).filter(|t| t.kind == topic_kind::RADIO) else {
                continue;
            };
            let mut pool = Vec::new();
            for &id in &topic.infos {
                let Some(info) = self.esm.infos.get(&id) else { continue };
                if !pool.is_empty() && !info.has(info_flags::RANDOM) {
                    break;
                }
                if self.eligible(machine, id, info) {
                    match self.files(id, info).filter(|_| !failed.contains(&id)) {
                        Some(files) => {
                            let song = info.responses[0].sound;
                            let segment = Segment { id, song, files };
                            if !info.has(info_flags::RANDOM) {
                                return Some(segment);
                            }
                            pool.push(segment);
                        }
                        None => queue.extend(info.choices.iter().copied()),
                    }
                }
                if info.has(info_flags::RANDOM_END) && !pool.is_empty() {
                    break;
                }
            }
            if !pool.is_empty() {
                // Deux INFO peuvent pointer vers le même SOUN malgré des numéros
                // de piste différents. Éviter la redite seulement si le jeu offre
                // réellement le choix dans ce groupe aléatoire.
                if self.last_song != 0 && pool.iter().any(|s| s.song != self.last_song) {
                    pool.retain(|s| s.song != self.last_song);
                }
                return Some(pool.swap_remove(rng.next_u64() as usize % pool.len()));
            }
        }
    }
}

/// Une seule lecture en cours. Le mélangeur est seul propriétaire des échantillons
/// après l'envoi : quand il lâche le morceau, on peut enchaîner, même si le menu a
/// suspendu le temps du jeu pendant une partie de la chanson.
#[derive(Default)]
pub struct Radio {
    pub tuned: Option<u32>,
    pub caption: String,
    segment: Option<Segment>,
    started: bool,
    playing: Weak<Clip>,
    reading: f32,
    loading: Option<Receiver<Option<Arc<Clip>>>>,
    failed: HashSet<u32>,
    last_song: u32,
    rng: Rng,
}

impl Radio {
    pub fn tune(&mut self, audio: &mut Audio, station: Option<u32>) {
        // Garder le récepteur le temps de vider un décodage annulé. Même en faisant
        // défiler les stations très vite, un seul morceau se décompresse à la fois.
        self.segment = None;
        self.started = false;
        self.playing = Weak::new();
        self.reading = 0.;
        self.caption.clear();
        self.failed.clear();
        self.last_song = 0;
        self.tuned = station;
        if !audio.tune(station.is_some()) && station.is_some() {
            self.tuned = None;
            self.caption = "Sortie audio indisponible".into();
        }
    }

    pub fn update(&mut self, dt: f32, audio: &mut Audio, esm: &EsmContents, machine: &mut Machine,
                  vfs: &Arc<VirtualFileSystem>) {
        if let Some(rx) = &self.loading {
            let clip = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
                Ok(clip) => clip,
            };
            self.loading = None;
            if self.segment.is_some() {
                self.begin_line(audio, machine, clip);
                return;
            }
        }
        let Some(form) = self.tuned else { return };
        self.reading = (self.reading - dt).max(0.);
        if self.playing.strong_count() != 0 || self.reading > 0. {
            return;
        }
        self.caption.clear();
        let Some(station) = esm.stations.iter().find(|s| s.form == form) else {
            self.tune(audio, None);
            return;
        };
        if self.segment.as_ref().is_none_or(|s| s.files.is_empty()) {
            let prev = self.segment.take().map(|s| s.id);
            if let Some(id) = prev.filter(|_| self.started) {
                machine.run_info(id, true, form);
            }
            self.started = false;
            let guide = Guide { esm, station, vfs, last_song: self.last_song };
            self.segment = guide.next(machine, &mut self.rng, prev, &self.failed);
        }
        let Some(line) = self.segment.as_ref().and_then(|s| s.files.front()) else {
            self.tune(audio, None);
            self.caption = "Aucune émission disponible".into();
            return;
        };
        if let Some(path) = line.file.clone() {
            let vfs = vfs.clone();
            let (tx, rx) = channel();
            self.loading = Some(rx);
            let _ = std::thread::Builder::new().name("radio".into()).spawn(move || {
                let clip = vfs.read(&path).ok().and_then(|bytes| decode::decode(&bytes));
                let _ = tx.send(clip);
            });
        } else {
            self.begin_line(audio, machine, None);
        }
    }

    fn begin_line(&mut self, audio: &mut Audio, machine: &mut Machine, clip: Option<Arc<Clip>>) {
        let (Some(segment), Some(form)) = (&mut self.segment, self.tuned) else { return };
        let Some(line) = segment.files.pop_front() else { return };
        if let Some(clip) = clip {
            self.playing = Arc::downgrade(&clip);
            if !audio.broadcast(clip) {
                self.tune(audio, None);
                return;
            }
        } else if !line.subtitle.trim().is_empty() {
            // Comme pour les dialogues, le texte prend le relais des voix absentes.
            // Le script de l'annonce doit tourner pour rendre la main aux chansons.
            self.reading = dialogue::reading_time(&line.subtitle);
        } else {
            // Ne pas réessayer à chaque image ni valider une chanson que personne
            // n'a entendue. Changer de station permet de retenter les fichiers.
            self.failed.insert(segment.id);
            self.segment = None;
            return;
        }
        self.caption = line.subtitle;
        if !self.started {
            self.started = true;
            if segment.song != 0 {
                self.last_song = segment.song;
            }
            machine.mark_said(segment.id, form);
            machine.run_info(segment.id, false, form);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::mixer::Command;
    use crate::formats::esm::{self, Quest, Topic, dialogue::Response};
    use crate::vfs;

    fn broadcast() -> EsmContents {
        let mut esm = EsmContents::default();
        esm.stations.push(Station::default());
        esm.stations[0].form = 42;
        esm.stations[0].quests.push(5);
        esm.quests.insert(5, Quest {
            editor_id: "Onde".into(), name: String::new(), script: 0, start_enabled: true, repeats: false,
            priority: 0, delay: 0., stages: Vec::new(), objectives: Vec::new(),
        });
        esm.forms_by_name.insert("radiohello".into(), 1);
        esm.topics.insert(1, Topic { kind: topic_kind::RADIO, infos: vec![10], ..Default::default() });
        esm.infos.insert(10, Info {
            topic: 1, quest: 5, flags: info_flags::SAY_ONCE,
            responses: vec![Response { text: "Bulletin".into(), ..Default::default() }],
            ..Default::default()
        });
        esm
    }

    #[test]
    fn an_announcement_without_a_voice_is_read_once_and_does_not_loop() {
        let esm = broadcast();
        let mut machine = Machine::load(&esm);
        let (mut audio, _rx) = Audio::test_output();
        let mut radio = Radio::default();
        let vfs = Arc::default();
        radio.tune(&mut audio, Some(42));
        radio.update(0., &mut audio, &esm, &mut machine, &vfs);
        assert_eq!(radio.caption, "Bulletin");
        assert!(machine.said(10));
        radio.update(1., &mut audio, &esm, &mut machine, &vfs);
        assert_eq!(radio.tuned, Some(42));
        radio.update(10., &mut audio, &esm, &mut machine, &vfs);
        assert_eq!(radio.tuned, None);
    }

    #[test]
    fn a_missing_file_can_lead_to_another_topic_but_not_cross_stations() {
        let mut esm = broadcast();
        let intro = esm.infos.get_mut(&10).unwrap();
        intro.responses[0].sound = 18;
        intro.choices = vec![1, 2];
        esm.topics.insert(2, Topic { kind: topic_kind::RADIO, infos: vec![20], ..Default::default() });
        esm.infos.insert(20, Info {
            topic: 2, quest: 5, responses: vec![Response { text: "Suite".into(), ..Default::default() }],
            ..Default::default()
        });
        let mut machine = Machine::load(&esm);
        let mut rng = Rng::default();
        let vfs = VirtualFileSystem::default();
        let next = |machine: &mut Machine, rng: &mut Rng, esm: &EsmContents| {
            Guide { esm, station: &esm.stations[0], vfs: &vfs, last_song: 0 }
                .next(machine, rng, None, &HashSet::new()).map(|s| s.id)
        };
        assert_eq!(next(&mut machine, &mut rng, &esm), Some(20));
        assert!(!machine.said(10));
        esm.stations[0].quests.clear();
        assert_eq!(next(&mut machine, &mut rng, &esm), None);
    }

    #[test]
    fn switching_off_discards_a_pending_decode_and_its_script() {
        let esm = broadcast();
        let mut machine = Machine::load(&esm);
        let (mut audio, output) = Audio::test_output();
        let mut radio = Radio::default();
        radio.tune(&mut audio, Some(42));
        let (tx, rx) = channel();
        radio.loading = Some(rx);
        radio.segment = Some(Segment {
            id: 10, song: 25, files: VecDeque::from([Line { file: Some("a.mp3".into()), subtitle: String::new() }]),
        });
        radio.tune(&mut audio, None);
        tx.send(Some(Arc::new(Clip { channels: 1, rate: 44100, samples: vec![1.] }))).unwrap();
        radio.update(1., &mut audio, &esm, &mut machine, &Arc::default());
        assert!(radio.loading.is_none());
        assert!(!machine.said(10));
        assert!(!output.try_iter().any(|cmd| matches!(cmd, Command::Start(_))));
    }

    #[test]
    #[ignore = "nécessite le plugin et les chansons de Fallout New Vegas"]
    fn installed_radio_plays_the_games_music() {
        let data = std::env::var_os("FNV_DATA").map(std::path::PathBuf::from).unwrap_or_else(vfs::default_data_path);
        let vfs = VirtualFileSystem::mount(data).unwrap();
        let esm = esm::load(&vfs.data_path().join(crate::DEFAULT_ESM)).unwrap();
        let mut machine = Machine::load(&esm);
        let mut rng = Rng::default();
        let mut heard = HashSet::new();
        for station in &esm.stations {
            let mut guide = Guide { esm: &esm, station, vfs: &vfs, last_song: 0 };
            let mut previous = None;
            for _ in 0..80 {
                let Some(s) = guide.next(&mut machine, &mut rng, previous, &HashSet::new()) else { break };
                assert!(station.quests.contains(&esm.infos[&s.id].quest));
                if s.song != 0 {
                    let path = s.files[0].file.as_ref().unwrap();
                    if heard.is_empty() {
                        let clip = decode::decode(&vfs.read(path).unwrap()).unwrap();
                        assert!(clip.samples.iter().any(|v| v.abs() > 0.01));
                    }
                    assert_ne!(s.song, guide.last_song);
                    guide.last_song = s.song;
                    heard.insert(s.song);
                }
                machine.mark_said(s.id, station.form);
                machine.run_info(s.id, false, station.form);
                machine.run_info(s.id, true, station.form);
                previous = Some(s.id);
            }
        }
        assert!(heard.len() > 10);
    }
}
