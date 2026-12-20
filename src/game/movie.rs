//! Jouer une vidéo du jeu : la cinématique d'ouverture.
//!
//! Le décodage tourne sur deux fils à part, jamais sur celui de l'image :
//!
//! - **le son** est décodé d'un bloc avant que la lecture commence. Toute la piste de la
//!   cinématique tient en 0,6 seconde de calcul (4 min 50 de stéréo à 48 kHz, 111 Mo de
//!   flottants), et la confier entière au mélangeur évite d'avoir à le nourrir au fil de l'eau ;
//! - **les images** sont décodées en avance, trois au plus, et attendent leur heure dans une file.
//!   Le décodeur en sort 560 par seconde quand rien ne le retient : il a dix-huit fois de marge.
//!
//! **L'horloge est celle du son.** Elle ne démarre qu'une fois la piste prête et lancée, et chaque
//! image s'affiche quand l'horloge atteint son heure. Une image en retard n'est pas montrée
//! « quand même » : la suivante la remplace, et la vidéo reste synchrone avec la voix, ce qui est
//! tout ce qu'un spectateur remarque.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::Instant;

use crate::audio::decode::Clip;
use crate::formats::bink::{self, AudioDecoder, Header, VideoDecoder};

/// Nom sous lequel l'interface désigne l'image en cours.
pub const IMAGE_KEY: &str = "<cinematique>";

/// La cinématique d'ouverture, celle que `VCG00` lance par `PlayBink "FNVIntro.bik"`.
pub const INTRO: &str = "FNVIntro.bik";

/// Lecture et captures partagent la même ouverture. Même pour une seule image,
/// inutile de copier toute la vidéo en mémoire.
pub(crate) fn map_video(data: &Path, name: &str) -> Result<memmap2::Mmap, String> {
    let file = crate::vfs::open_video(data, name)
        .map_err(|e| format!("{} : {e}", data.join("Video").join(name).display()))?;
    // SAFETY : les vidéos du jeu ne sont pas réécrites pendant qu'on les lit.
    unsafe { memmap2::Mmap::map(&file) }.map_err(|e| e.to_string())
}

/// Images décodées d'avance. Trois suffisent à absorber un à-coup du fil de décodage ; davantage
/// ne ferait que tenir 3,7 Mo de mémoire de plus par image.
const AHEAD: usize = 3;

pub struct Movie {
    pub width: u32,
    pub height: u32,
    frame_duration: f64,
    frame_count: usize,
    frames: Receiver<(usize, Vec<u8>)>,
    /// La piste son, tant qu'elle se décode. `None` une fois reçue.
    audio: Option<Receiver<Option<Arc<Clip>>>>,
    cancel_audio: Arc<AtomicBool>,
    /// La prochaine image décodée, en attente de son heure.
    next: Option<(usize, Vec<u8>)>,
    /// Le fil de décodage a fini, ou s'est arrêté sur une erreur.
    exhausted: bool,
    shown: Option<usize>,
    clock: Option<Instant>,
}

impl Drop for Movie {
    fn drop(&mut self) {
        // Le canal vidéo se ferme avec le lecteur. Le son, envoyé en un seul bloc,
        // doit aussi pouvoir s'arrêter si on passe l'intro avant la première image.
        self.cancel_audio.store(true, Ordering::Relaxed);
    }
}

impl Movie {
    /// Ouvre une vidéo de `Data\Video` et lance son décodage.
    pub fn open(data: &Path, name: &str) -> Result<Self, String> {
        let map = Arc::new(map_video(data, name)?);
        let header = Arc::new(bink::parse_header(&map)?);
        println!(
            "[Vidéo] {name} : {}x{}, {} images ({:.0} s), {} piste(s) son.",
            header.width,
            header.height,
            header.frames.len(),
            header.duration(),
            header.audio.len()
        );

        let (frame_tx, frames) = sync_channel(AHEAD);
        {
            let (map, header) = (map.clone(), header.clone());
            std::thread::Builder::new()
                .name("video".into())
                .spawn(move || {
                    let mut decoder = VideoDecoder::new(&header);
                    let full_range = decoder.full_range();
                    for index in 0..header.frames.len() {
                        let Some(packet) = bink::packet(&map, &header, index) else { break };
                        let frame = match decoder.decode(packet.video) {
                            Ok(frame) => frame,
                            Err(e) => {
                                eprintln!("[Vidéo] Image {index} : {e} — lecture arrêtée.");
                                break;
                            }
                        };
                        let mut rgba = Vec::new();
                        frame.to_rgba(full_range, &mut rgba);
                        // Le lecteur a été fermé : plus personne n'attend la suite.
                        if frame_tx.send((index, rgba)).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }

        let (audio_tx, audio) = sync_channel(1);
        let cancel_audio = Arc::new(AtomicBool::new(false));
        {
            let cancelled = cancel_audio.clone();
            let (map, header) = (map.clone(), header.clone());
            std::thread::Builder::new()
                .name("video-son".into())
                .spawn(move || {
                    let _ = audio_tx.send(decode_audio(&map, &header, &cancelled));
                })
                .map_err(|e| e.to_string())?;
        }

        Ok(Self {
            width: header.width,
            height: header.height,
            frame_duration: header.frame_duration(),
            frame_count: header.frames.len(),
            frames,
            audio: Some(audio),
            cancel_audio,
            next: None,
            exhausted: false,
            shown: None,
            clock: None,
        })
    }

    /// La piste son, une fois décodée : `Some(None)` si la vidéo est muette, `None` tant qu'elle
    /// n'est pas prête. Ne rend la piste qu'une fois.
    pub fn audio_ready(&mut self) -> Option<Option<Arc<Clip>>> {
        let receiver = self.audio.as_ref()?;
        let clip = match receiver.try_recv() {
            Ok(clip) => clip,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        self.audio = None;
        Some(clip)
    }

    /// Démarre l'horloge : à appeler au moment exact où le son part.
    pub fn start(&mut self) {
        self.clock = Some(Instant::now());
    }

    pub fn started(&self) -> bool {
        self.clock.is_some()
    }

    /// L'image à afficher maintenant, si elle a changé depuis la dernière fois.
    pub fn frame_due(&mut self) -> Option<Vec<u8>> {
        let clock = self.clock?;
        let due = (clock.elapsed().as_secs_f64() / self.frame_duration) as usize;
        let mut latest = None;
        loop {
            if self.next.is_none() {
                match self.frames.try_recv() {
                    Ok(frame) => self.next = Some(frame),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.exhausted = true;
                        break;
                    }
                }
            }
            match &self.next {
                Some((index, _)) if *index <= due => latest = self.next.take(),
                _ => break,
            }
        }
        let (index, rgba) = latest?;
        self.shown = Some(index);
        Some(rgba)
    }

    /// La vidéo est arrivée au bout : sa dernière image a fait son temps, ou le décodage s'est
    /// arrêté et il ne reste rien à montrer.
    pub fn finished(&self) -> bool {
        self.clock.is_some_and(|clock| self.finished_at(clock.elapsed().as_secs_f64()))
    }

    fn finished_at(&self, elapsed: f64) -> bool {
        // Le canal se ferme dès l'envoi de la dernière image. La retirer à cet instant
        // la ferait disparaître avant le dessin et couperait aussi la fin du son.
        let interrupted = self.exhausted && self.shown.is_none_or(|i| i + 1 < self.frame_count);
        interrupted || elapsed >= self.frame_count as f64 * self.frame_duration
    }

    /// Décode d'un trait l'image affichée à `seconds` : pour une capture, qui n'a pas le temps
    /// d'attendre.
    pub fn frame_at(data: &Path, name: &str, seconds: f64) -> Result<(Vec<u8>, u32, u32), String> {
        let bytes = map_video(data, name)?;
        let header = bink::parse_header(&bytes)?;
        let target = ((seconds / header.frame_duration()) as usize).min(header.frames.len() - 1);
        let mut decoder = VideoDecoder::new(&header);
        let full_range = decoder.full_range();
        let mut rgba = Vec::new();
        for index in 0..=target {
            let packet = bink::packet(&bytes, &header, index).ok_or("image illisible")?;
            let frame = decoder.decode(packet.video)?;
            if index == target {
                frame.to_rgba(full_range, &mut rgba);
            }
        }
        Ok((rgba, header.width, header.height))
    }
}

/// Toute la première piste son, en un clip. `None` si la vidéo est muette ou illisible.
fn decode_audio(data: &[u8], header: &Header, cancelled: &AtomicBool) -> Option<Arc<Clip>> {
    let track = header.audio.first()?;
    let mut decoder = match AudioDecoder::new(track) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[Vidéo] Son ignoré : {e}");
            return None;
        }
    };
    let started = Instant::now();
    let mut samples = Vec::with_capacity((header.duration() * track.rate as f64) as usize * decoder.channels());
    for index in 0..header.frames.len() {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let packet = bink::packet(data, header, index)?;
        if let Some(audio) = packet.audio.first()
            && let Err(e) = decoder.decode(audio, &mut samples)
        {
            eprintln!("[Vidéo] Son de l'image {index} : {e} — la suite est muette.");
            break;
        }
    }
    println!(
        "[Vidéo] Son décodé en {:.2?} : {:.1} s.",
        started.elapsed(),
        samples.len() as f64 / decoder.channels() as f64 / decoder.rate() as f64
    );
    Some(Arc::new(Clip { samples, channels: decoder.channels() as u16, rate: decoder.rate() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Le décodeur a déjà envoyé ses images et fermé le canal.
    fn movie(announced: usize, decoded: usize) -> Movie {
        let (tx, frames) = sync_channel(decoded);
        for i in 0..decoded {
            tx.send((i, vec![i as u8])).unwrap();
        }
        Movie {
            width: 1,
            height: 1,
            frame_duration: 0.04,
            frame_count: announced,
            frames,
            audio: None,
            cancel_audio: Arc::new(AtomicBool::new(false)),
            next: None,
            exhausted: false,
            shown: None,
            clock: None,
        }
    }

    #[test]
    fn last_frame_stays_until_its_deadline() {
        let mut film = movie(1, 1);
        assert!(!film.finished());
        film.start();
        assert_eq!(film.frame_due(), Some(vec![0]));
        assert!(!film.finished_at(0.039));
        assert!(film.finished_at(0.040));
    }

    #[test]
    fn interrupted_movie_ends_without_waiting_for_missing_frames() {
        for decoded in 0..=1 {
            let mut film = movie(50, decoded);
            film.start();
            film.frame_due();
            assert!(film.finished_at(0.001));
        }
    }
}
