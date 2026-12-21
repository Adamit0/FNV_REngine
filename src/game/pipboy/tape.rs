//! Les holodisques du Pip-Boy. Le sujet d'une note fournit ses phrases,
//! sans ouvrir de conversation, exécuter ses scripts ni marquer une réplique dite.

use std::sync::{Arc, Weak, mpsc::{Receiver, TryRecvError, channel}};
use std::time::Instant;

use crate::audio::{Audio, decode::{self, Clip}, mixer::Bus};
use crate::formats::esm::{EsmContents, Info, Note};
use crate::game::dialogue;
use crate::vfs::VirtualFileSystem;

use super::{DataPage, Tiles, fit_words};

/// Neuf notes vocales ont chacune un sujet à une seule réplique. Une autre
/// pointe vers un sujet commun à 5 300 répliques sans désigner laquelle.
fn recording(esm: &EsmContents, id: u32) -> Option<(u32, u32, &Info)> {
    let &Note::Recording { topic, speaker } = esm.notes.get(&id)? else { return None };
    let &[line] = esm.topics.get(&topic)?.infos.as_slice() else { return None };
    let info = esm.infos.get(&line)?;
    if info.responses.is_empty() || (info.speaker != 0 && info.speaker != speaker) {
        return None;
    }
    Some((speaker, line, info))
}

type Pending = Receiver<Option<Arc<Clip>>>;

fn load(esm: &EsmContents, id: u32, vfs: &Arc<VirtualFileSystem>) -> Option<Pending> {
    let (speaker, line, info) = recording(esm, id)?;
    let voice = esm.resolved_actor(speaker)?.voice;
    let files: Option<Vec<_>> = info.responses.iter()
        .map(|r| dialogue::voice_path(esm, voice, line, r.number)).collect();
    let files = files?;
    let vfs = vfs.clone();
    let (tx, rx) = channel();
    std::thread::Builder::new().name("holodisque".into()).spawn(move || {
        let parts = files.iter().map(|path| decode::decode(&vfs.read(path).ok()?));
        let _ = tx.send(join(parts));
    }).ok()?;
    Some(rx)
}

/// Les 79 phrases françaises sont en mono à 24 kHz. Les assembler hors du fil
/// audio évite un trou entre deux phrases. La plus longue bande occupe 7 Mio.
/// Au-delà de 32 Mio, ou si une partie manque, garder le texte entier.
fn join(parts: impl Iterator<Item = Option<Arc<Clip>>>) -> Option<Arc<Clip>> {
    let mut tape = Clip::default();
    for part in parts {
        let part = part?;
        if tape.samples.is_empty() {
            tape.rate = part.rate;
            tape.channels = part.channels;
        }
        if part.rate != tape.rate || part.channels != tape.channels
            || part.samples.len() > 8 * 1024 * 1024 - tape.samples.len()
        {
            return None;
        }
        tape.samples.extend_from_slice(&part.samples);
    }
    (!tape.samples.is_empty()).then(|| Arc::new(tape))
}

struct Voice {
    id: u64,
    clip: Weak<Clip>,
    started: Instant,
}

/// Un seul décodage à la fois, même quand le joueur parcourt les notes très vite.
#[derive(Default)]
pub struct Player {
    note: Option<u32>,
    loading: Option<(u32, Pending)>,
    voice: Option<Voice>,
    text: bool,
}

impl Player {
    pub fn playing(&self) -> bool {
        self.voice.is_some()
    }

    fn stop(&mut self, audio: &mut Audio) {
        if let Some(v) = self.voice.take() {
            audio.stop_voice(v.id);
        }
        self.note = None;
        self.text = false;
    }

    pub fn toggle(&mut self, audio: &mut Audio, id: u32, text: bool) {
        let off = self.note == Some(id) && text == self.text;
        self.stop(audio);
        if !off {
            self.note = Some(id);
            self.text = text;
        }
    }

    pub fn update(&mut self, selected: Option<u32>, audio: &mut Audio, esm: &EsmContents,
                  vfs: Option<&Arc<VirtualFileSystem>>) {
        if self.note.is_some() && self.note != selected {
            self.stop(audio);
        }
        if let Some((id, rx)) = &self.loading {
            let clip = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
                Ok(clip) => clip,
            };
            let wanted = self.note == Some(*id) && !self.text;
            self.loading = None;
            if wanted {
                self.voice = clip.and_then(|clip| {
                    let weak = Arc::downgrade(&clip);
                    let id = audio.play_clip(clip, Bus::Recording)?;
                    Some(Voice { id, clip: weak, started: Instant::now() })
                });
                self.text = self.voice.is_none();
                return;
            }
        }
        if let Some(v) = &self.voice {
            // Comme pour la radio, c'est le mélangeur qui signale la fin réelle.
            if v.clip.strong_count() == 0 {
                self.voice = None;
                self.note = None;
            }
        } else if let Some(id) = self.note.filter(|_| !self.text) {
            self.loading = vfs.and_then(|v| load(esm, id, v)).map(|rx| (id, rx));
            self.text = self.loading.is_none();
        }
    }
}

impl DataPage {
    pub(super) fn recording(&self, tiles: &mut Tiles, esm: &EsmContents, tape: &Player, id: u32) -> f32 {
        let Some((_, _, info)) = recording(esm, id) else { return 0. };
        let Some(data) = self.data else { return 0. };
        let active = tape.note == Some(id);
        if active && tape.text {
            let Some(text) = self.text else { return 0. };
            if self.reading != Some(id) {
                let body = info.responses.iter().map(|r| r.text.trim()).filter(|s| !s.is_empty())
                    .collect::<Vec<_>>().join("\n\n");
                let body = if body.is_empty() { "Enregistrement indisponible" } else { &body };
                tiles.set(text, "string", fit_words(tiles, text, body));
            }
            return 1.;
        }
        let mut fraction = 0.;
        let label = if let Some(v) = tape.voice.as_ref().filter(|_| active)
            && let Some(clip) = v.clip.upgrade()
        {
            let duration = clip.seconds();
            let elapsed = v.started.elapsed().as_secs_f32();
            let left = (duration - elapsed).ceil() as u32;
            fraction = (elapsed / duration).min(1.);
            format!("{}:{:02}\n{} (Entrée)", left / 60, left % 60, esm.text("sStopAudio", "Arrêter"))
        } else if active {
            "Chargement…".to_string()
        } else {
            format!("{} (Entrée)\nTexte (Espace)", esm.text("sPlayAudio", "Écouter"))
        };
        tiles.set(data, "_itemstringinfo", label);
        tiles.set(data, "_audiofilecompletion", fraction);
        3.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Topic, dialogue::Response};

    fn part(value: f32) -> Option<Arc<Clip>> {
        Some(Arc::new(Clip { samples: vec![value; 3], rate: 24000, channels: 1 }))
    }

    #[test]
    fn a_recording_is_one_complete_ordered_track_or_text() {
        let clip = join([part(0.5), part(-0.5)].into_iter()).unwrap();
        assert_eq!(clip.samples, [0.5, 0.5, 0.5, -0.5, -0.5, -0.5]);
        assert!(join([part(1.), None, part(0.)].into_iter()).is_none());
        let other = Some(Arc::new(Clip { samples: vec![1.], rate: 44100, channels: 1 }));
        assert!(join([part(1.), other].into_iter()).is_none());
    }

    #[test]
    fn a_shared_topic_is_not_a_tape() {
        let mut esm = EsmContents::default();
        esm.notes.insert(1, Note::Recording { topic: 2, speaker: 3 });
        esm.topics.insert(2, Topic { infos: vec![4], ..Default::default() });
        esm.infos.insert(4, Info { speaker: 3, responses: vec![Response::default()], ..Default::default() });
        assert_eq!(recording(&esm, 1).unwrap().1, 4);
        esm.topics.get_mut(&2).unwrap().infos.push(5);
        assert!(recording(&esm, 1).is_none());
        esm.topics.get_mut(&2).unwrap().infos.pop();
        esm.infos.get_mut(&4).unwrap().speaker = 6;
        assert!(recording(&esm, 1).is_none());
    }

    #[test]
    fn late_audio_cannot_replace_the_transcript_or_a_new_selection() {
        let (mut audio, out) = Audio::test_output();
        let esm = EsmContents::default();
        let (tx, rx) = channel();
        let mut player = Player { note: Some(1), loading: Some((1, rx)), ..Default::default() };
        player.toggle(&mut audio, 1, true);
        tx.send(part(1.)).unwrap();
        player.update(Some(1), &mut audio, &esm, None);
        assert!(player.text && !player.playing());
        let (tx, rx) = channel();
        player.toggle(&mut audio, 1, false);
        player.loading = Some((1, rx));
        player.update(Some(2), &mut audio, &esm, None);
        tx.send(part(1.)).unwrap();
        player.update(Some(2), &mut audio, &esm, None);
        assert!(player.note.is_none() && player.loading.is_none());
        assert!(out.try_recv().is_err());
    }

    #[test]
    #[ignore = "nécessite le plugin et les voix de Fallout New Vegas"]
    fn installed_holotape_plays_the_speakers_own_lines() {
        use crate::{formats::esm, vfs};
        let data = std::env::var_os("FNV_DATA").map(std::path::PathBuf::from).unwrap_or_else(vfs::default_data_path);
        let vfs = Arc::new(VirtualFileSystem::mount(&data).unwrap());
        let esm = esm::load(&data.join(crate::DEFAULT_ESM)).unwrap();
        let mut played = 0;
        for &id in esm.notes.keys() {
            let Some(rx) = load(&esm, id, &vfs) else { continue };
            let Some(clip) = rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap() else { continue };
            assert!(clip.samples.iter().all(|x| x.is_finite()));
            assert!(clip.samples.iter().any(|x| x.abs() > 0.001));
            played += 1;
        }
        assert!(played > 0);
    }
}
