//! La banque de sons : du record `SOUN` au tableau d'échantillons.
//!
//! Entre les deux, deux embûches que le format ne signale nulle part.
//!
//! **Un son n'est pas toujours un fichier.** 1 620 des 3 190 records du plugin nomment un
//! *dossier* — leur `FNAM` se termine par une contre-oblique — et le moteur doit y tirer une
//! variante au sort à chaque déclenchement. C'est ce qui fait que huit pas dans le sable ne
//! sonnent pas huit fois la même chose ; le sable en propose neuf, la terre huit.
//!
//! **Un `.wav` n'est pas toujours un `.wav`.** Les records ont été écrits quand tous les sons
//! étaient en PCM ; le jeu en a recomprimé une partie en Vorbis sans réécrire les records. Le
//! feu de camp `EMTCampfireInactive02` annonce `fx\amb\amb_campfireinactive_lp.wav` là où
//! l'archive ne contient que le `.ogg`. Chercher l'extension annoncée et s'arrêter là ferait
//! taire un son sur trois.

use std::collections::HashMap;
use std::sync::Arc;

use crate::formats::esm::Sound;
use crate::vfs::VirtualFileSystem;

use super::decode::{self, Clip};

/// Durée au-delà de laquelle un son n'est plus gardé en mémoire.
///
/// Un effet dure moins d'une seconde et sera rejoué mille fois : le garder décodé coûte 190 Ko et
/// évite autant de lectures d'archive. Une musique dure quatre minutes, ne se joue qu'une fois, et
/// occuperait 84 Mo — soit davantage que toutes les textures d'une cellule.
const CACHE_LIMIT: f32 = 12.0;

/// Plafond total du cache, en octets.
///
/// Nécessaire, et pas seulement prudent : décoder le catalogue entier — ce que fait la commande
/// `sons` — demande 1,2 Go. Une partie n'en réclame qu'une fraction, mais rien ne garantit
/// qu'une longue traversée n'y arrive pas. Passé ce seuil, les sons continuent d'être joués ; ils
/// sont simplement relus depuis l'archive à chaque fois.
const CACHE_BUDGET: usize = 192 * 1024 * 1024;

/// Extensions à essayer, dans l'ordre, quand celle du record ne mène à rien.
const EXTENSIONS: [&str; 3] = ["ogg", "wav", "mp3"];

/// Générateur pseudo-aléatoire xorshift.
///
/// Le semis d'herbe et les particules en ont un aussi, volontairement déterministe pour que deux
/// captures d'écran se comparent. Celui-ci a le besoin inverse : deux pas de suite ne doivent pas
/// tirer la même variante. Rien à partager, donc, que quatre lignes d'arithmétique.
pub struct Rng(u64);

impl Default for Rng {
    fn default() -> Self {
        Self::new(0x5EED)
    }
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Flottant dans [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u32 << 24) as f32
    }

    /// Un élément au hasard, ou `None` si la tranche est vide.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        items.get(self.next_u64() as usize % items.len().max(1))
    }
}

/// Ce que la banque a réussi — ou non — à retrouver, pour pouvoir le dire au chargement.
#[derive(Debug, Default, Clone, Copy)]
pub struct BankStats {
    /// Sons dont le fichier a été trouvé du premier coup.
    pub direct: u32,
    /// Sons retrouvés en changeant l'extension annoncée par le record.
    pub re_extended: u32,
    /// Sons qui nomment un dossier de variantes.
    pub folders: u32,
    /// Sons introuvables.
    pub missing: u32,
    /// Sons décodés et gardés en mémoire.
    pub cached: u32,
    /// Octets occupés par les échantillons gardés.
    pub cached_bytes: usize,
}

pub struct SoundBank {
    vfs: Arc<VirtualFileSystem>,
    /// Contenu des dossiers de sons, indexé une fois pour toutes.
    folders: HashMap<String, Vec<String>>,
    /// Variantes possibles de chaque record, résolues à la première utilisation.
    resolved: HashMap<u32, Vec<String>>,
    /// Échantillons déjà décodés. `None` mémorise un échec, pour ne pas le refaire mille fois.
    clips: HashMap<String, Option<Arc<Clip>>>,
    rng: Rng,
    pub stats: BankStats,
}

impl SoundBank {
    pub fn new(vfs: Arc<VirtualFileSystem>, seed: u64) -> Self {
        let folders = vfs.folder_index(&["sound", "music"]);
        Self {
            vfs,
            folders,
            resolved: HashMap::new(),
            clips: HashMap::new(),
            rng: Rng::new(seed),
            stats: BankStats::default(),
        }
    }

    pub fn folder_count(&self) -> usize {
        self.folders.len()
    }

    /// Les chemins jouables d'un record, résolus une fois puis mémorisés.
    pub fn variants_of(&mut self, id: u32, sound: &Sound) -> &[String] {
        if !self.resolved.contains_key(&id) {
            let key = normalize(&format!("sound\\{}", sound.file.trim_start_matches('\\')));
            let (paths, stat) = if key.ends_with('\\') {
                (self.folders.get(&key).cloned().unwrap_or_default(), 0)
            } else if self.vfs.exists(&key) {
                (vec![key], 1)
            } else {
                match re_extend(&self.vfs, &key) {
                    Some(path) => (vec![path], 2),
                    None => (Vec::new(), 3),
                }
            };
            match (stat, paths.is_empty()) {
                (_, true) => self.stats.missing += 1,
                (0, _) => self.stats.folders += 1,
                (1, _) => self.stats.direct += 1,
                _ => self.stats.re_extended += 1,
            }
            self.resolved.insert(id, paths);
        }
        &self.resolved[&id]
    }

    /// Tire une variante du record et rend ses échantillons.
    pub fn clip(&mut self, id: u32, sound: &Sound) -> Option<Arc<Clip>> {
        let count = self.variants_of(id, sound).len();
        if count == 0 {
            return None;
        }
        let path = self.resolved[&id][self.rng.next_u64() as usize % count].clone();
        self.load(&path)
    }

    /// Charge un fichier précis, en passant par le cache quand il est assez court.
    pub fn load(&mut self, path: &str) -> Option<Arc<Clip>> {
        if let Some(cached) = self.clips.get(path) {
            return cached.clone();
        }
        let clip = self.vfs.read(path).ok().and_then(|bytes| decode::decode(&bytes));

        // Les longs — musiques, ambiances de plusieurs minutes — ne sont pas gardés : ils
        // occuperaient plus de mémoire que le décor et ne se rejouent pas.
        let keep = self.stats.cached_bytes < CACHE_BUDGET
            && clip.as_ref().is_none_or(|c| c.seconds() <= CACHE_LIMIT);
        if keep {
            if let Some(c) = &clip {
                self.stats.cached += 1;
                self.stats.cached_bytes += c.samples.len() * 4;
            }
            self.clips.insert(path.to_string(), clip.clone());
        }
        clip
    }

    pub fn random(&mut self) -> &mut Rng {
        &mut self.rng
    }
}

/// Met un chemin dans la forme des archives : contre-obliques, minuscules.
fn normalize(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

/// Cherche le même fichier sous une autre extension.
pub(crate) fn re_extend(vfs: &VirtualFileSystem, key: &str) -> Option<String> {
    let stem = key.rsplit_once('.').map_or(key, |(s, _)| s);
    EXTENSIONS.iter().map(|ext| format!("{stem}.{ext}")).find(|candidate| vfs.exists(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_keeps_its_folder_but_loses_its_case() {
        assert_eq!(normalize("FX/AMB/Feu.WAV"), "fx\\amb\\feu.wav");
    }

    /// Le tirage doit rester dans les bornes, y compris sur une liste vide.
    #[test]
    fn picking_from_an_empty_list_gives_nothing() {
        let mut rng = Rng::new(1);
        let empty: [u32; 0] = [];
        assert!(rng.pick(&empty).is_none());
        assert!(rng.pick(&[7u32]).copied() == Some(7));
    }

    /// Neuf variantes tirées deux cents fois doivent toutes sortir : sinon la marche
    /// répéterait toujours le même pas.
    #[test]
    fn every_variant_comes_up() {
        let mut rng = Rng::new(0x5EED);
        let variants: Vec<u32> = (0..9).collect();
        let mut seen = [false; 9];
        for _ in 0..200 {
            seen[*rng.pick(&variants).unwrap() as usize] = true;
        }
        assert!(seen.iter().all(|&s| s), "variantes jamais tirées : {seen:?}");
    }
}
