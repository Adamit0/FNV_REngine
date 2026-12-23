//! Les longs fichiers, lus et décodés hors du fil du jeu.
//!
//! Une piste de lieu dure deux minutes : 46 Mo une fois décodée, et un quart de seconde de travail.
//! La banque des bruits, elle, décode sur place, ce qui ne convient qu'à des sons brefs.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use super::decode::{self, Clip};
use crate::vfs::VirtualFileSystem;

/// Combien de temps un fichier qui ne joue plus reste en mémoire.
const IDLE: f32 = 20.0;
/// Au-delà, la mémoire est rendue par un autre fil : la libérer prend plusieurs millisecondes.
const HEAVY: usize = 1 << 20;

pub enum Fetch {
    Waiting,
    Ready(Arc<Clip>),
    /// Absent ou illisible.
    Missing,
}

struct Shelf {
    clip: Option<Arc<Clip>>,
    idle: f32,
}

#[derive(Default)]
pub struct Loader {
    vfs: Option<Arc<VirtualFileSystem>>,
    pending: HashMap<String, Receiver<Option<Arc<Clip>>>>,
    ready: HashMap<String, Shelf>,
}

impl Loader {
    pub fn mount(&mut self, vfs: Arc<VirtualFileSystem>) {
        self.vfs = Some(vfs);
    }

    /// Demande un fichier. Le premier appel lance sa lecture, les suivants disent où elle en est.
    pub fn fetch(&mut self, path: &str) -> Fetch {
        if let Some(shelf) = self.ready.get_mut(path) {
            shelf.idle = 0.0;
            return shelf.clip.clone().map_or(Fetch::Missing, Fetch::Ready);
        }
        if let Some(coming) = self.pending.get(path) {
            let clip = match coming.try_recv() {
                Ok(clip) => clip,
                Err(TryRecvError::Empty) => return Fetch::Waiting,
                // Le décodeur a paniqué sur ce fichier : il est illisible, rien de plus.
                Err(TryRecvError::Disconnected) => None,
            };
            if clip.is_none() {
                eprintln!("[Audio] Morceau absent ou illisible : {path}");
            }
            self.pending.remove(path);
            self.ready.insert(path.to_string(), Shelf { clip: clip.clone(), idle: 0.0 });
            return clip.map_or(Fetch::Missing, Fetch::Ready);
        }
        let Some(vfs) = self.vfs.clone() else { return Fetch::Missing };
        let (tx, rx) = channel();
        let wanted = path.to_string();
        std::thread::spawn(move || {
            // Le plugin annonce parfois `.wav` là où l'archive range un `.ogg` ou un `.mp3`.
            let found = if vfs.exists(&wanted) { Some(wanted) } else { super::bank::re_extend(&vfs, &wanted) };
            let _ = tx.send(found.and_then(|path| vfs.read(&path).ok()).and_then(|bytes| decode::decode(&bytes)));
        });
        self.pending.insert(path.to_string(), rx);
        Fetch::Waiting
    }

    /// Oublie ce que plus rien ne joue. C'est ici, et jamais sur le fil de la carte son, que la
    /// mémoire est rendue : tant qu'une voix tient un morceau, il reste sur l'étagère.
    pub fn tick(&mut self, dt: f32) {
        self.ready.retain(|_, shelf| {
            if shelf.clip.as_ref().is_some_and(|clip| Arc::strong_count(clip) > 1) {
                shelf.idle = 0.0;
                return true;
            }
            shelf.idle += dt;
            if shelf.idle < IDLE {
                return true;
            }
            if let Some(clip) = shelf.clip.take().filter(|clip| clip.samples.len() > HEAVY) {
                std::thread::spawn(move || drop(clip));
            }
            false
        });
    }

    /// Dans les visites simulées, seul le décodage suit l'horloge réelle.
    #[cfg(test)]
    pub(super) fn wait_for_tracks(&mut self) {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        while let Some(path) = self.pending.keys().next().cloned() {
            while matches!(self.fetch(&path), Fetch::Waiting) {
                assert!(start.elapsed() < Duration::from_secs(30), "décodage bloqué : {path}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Range un silence de cette durée sous ce nom.
    #[cfg(test)]
    pub fn stock(&mut self, path: &str, seconds: f32) {
        let clip = Clip { samples: vec![0.1; (seconds * 100.0) as usize], channels: 1, rate: 100 };
        self.ready.insert(path.to_string(), Shelf { clip: Some(Arc::new(clip)), idle: 0.0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_stays_while_it_plays_then_leaves() {
        let mut loader = Loader::default();
        loader.stock("a", 1.0);
        let Fetch::Ready(clip) = loader.fetch("a") else { panic!() };
        loader.tick(IDLE * 2.0);
        assert!(matches!(loader.fetch("a"), Fetch::Ready(_)));
        drop(clip);
        loader.tick(IDLE * 2.0);
        assert!(matches!(loader.fetch("a"), Fetch::Missing), "sans archive montée, rien à relire");
    }
}
