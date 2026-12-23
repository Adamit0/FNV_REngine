//! Cache privé des niveaux ×2 calculés ici. Un seul écrivain et un quota
//! commun aux scènes. Un fichier absent, incomplet ou modifié est un échec
//! de lecture ordinaire. On ne parcourt jamais les dossiers du jeu.

use crate::formats::dds::DdsImage;
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAGIC: &[u8; 8] = b"RGE-BC1\x01";
const HEADER: u64 = 24;
const MAX_FILES: usize = 8192;

fn fingerprint(value: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

/// Identifier le contenu chargé, y compris les petits niveaux qui seront
/// renvoyés au GPU. Un mod peut remplacer son DDS entre les deux lectures.
pub(super) fn key(name: &str, image: &DdsImage) -> u64 {
    let mut h = DefaultHasher::new();
    (MAGIC, crate::vfs::bsa::normalize_path(name), image.mip_count()).hash(&mut h);
    for i in 0..image.mip_count() {
        image.mip(i as usize).hash(&mut h);
    }
    h.finish()
}

/// Conserver les décisions BC1 déjà présentes, y compris les refus.
pub(super) fn full_key(bc1: u64) -> u64 {
    fingerprint((bc1, b"rgba8-v1"))
}

/// N'invalider ni les succès ni les refus du filtre précédent.
pub(super) fn detail_key(bc1: u64) -> u64 {
    fingerprint((bc1, b"rgba8-detail-v1"))
}

pub(super) struct Cache {
    root: PathBuf,
    _lock: File,
    limit: u64,
    size: u64,
    writes_suspended: bool,
    entries: HashMap<u64, (u64, SystemTime)>,
}

impl Cache {
    pub(super) fn open(base: &Path, limit: u64) -> io::Result<Self> {
        let root = base.join("Textures/x2");
        for dir in [base, &base.join("Textures"), &root] {
            if dir.is_symlink() {
                return Err(io::Error::other("lien symbolique dans le chemin du cache"));
            }
            fs::create_dir_all(dir)?;
        }
        let lock_path = root.join(".rengine.lock");
        if lock_path.is_symlink() {
            return Err(io::Error::other("verrou du cache invalide"));
        }
        let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path)?;
        lock.try_lock()?;
        let mut cache = Self { root, _lock: lock, limit, size: 0, writes_suspended: false, entries: HashMap::new() };
        for file in fs::read_dir(&cache.root)? {
            let file = file?;
            let name = file.file_name();
            let Some(s) = name.to_str().and_then(|s| s.strip_prefix("bc1-")).and_then(|s| s.strip_suffix(".bin"))
            else {
                continue;
            };
            let Ok(id) = u64::from_str_radix(s, 16) else { continue };
            if file.path() != cache.path(id) || !file.file_type()?.is_file() {
                continue;
            }
            let m = file.metadata()?;
            cache.size += m.len();
            cache.entries.insert(id, (m.len(), m.modified()?));
        }
        cache.reserve(0)?;
        Ok(cache)
    }

    fn path(&self, id: u64) -> PathBuf {
        self.root.join(format!("bc1-{id:016x}.bin"))
    }

    fn file(&self, id: u64) -> io::Result<File> {
        let path = self.path(id);
        if !path.symlink_metadata()?.is_file() {
            return Err(io::Error::other("entrée de cache invalide"));
        }
        let mut file = OpenOptions::new().read(true).write(true).open(path)?;
        let mut header = [0; 16];
        file.read_exact(&mut header)?;
        if &header[..8] != MAGIC || header[8..] != id.to_le_bytes() {
            return Err(io::Error::other("fichier étranger au cache"));
        }
        Ok(file)
    }

    fn remove(&mut self, id: u64) -> io::Result<()> {
        // Ne jamais supprimer un fichier étranger sur la seule foi de son nom.
        drop(self.file(id)?);
        fs::remove_file(self.path(id))?;
        if let Some((bytes, _)) = self.entries.remove(&id) {
            self.size -= bytes;
        }
        Ok(())
    }

    fn reserve(&mut self, bytes: u64) -> io::Result<()> {
        if bytes > self.limit {
            return Err(io::Error::other("niveau plus grand que le cache"));
        }
        while self.size > self.limit - bytes || self.entries.len() + usize::from(bytes > 0) > MAX_FILES {
            let Some((&id, _)) = self.entries.iter().min_by_key(|(k, (_, modified))| (*modified, **k)) else { break };
            self.remove(id)?;
        }
        Ok(())
    }

    /// Un résultat vide signifie que l'original était préférable.
    pub(super) fn get(&mut self, id: u64, expected: usize) -> Option<Vec<u8>> {
        let mut f = self.file(id).ok()?;
        let len = f.metadata().ok()?.len().checked_sub(HEADER)?;
        if len != 0 && len != expected as u64 {
            return None;
        }
        let mut check = [0; 8];
        f.read_exact(&mut check).ok()?;
        let mut data = vec![0; len as usize];
        f.read_exact(&mut data).ok()?;
        if check != fingerprint((id, &data)).to_le_bytes() {
            return None;
        }
        let now = SystemTime::now();
        let _ = f.set_modified(now);
        self.entries.get_mut(&id)?.1 = now;
        Some(data)
    }

    /// Un niveau de 2048² couvre à lui seul 16 Mio, avant l'en-tête.
    fn fits(&self, bytes: usize) -> bool {
        self.limit.checked_sub(HEADER).is_some_and(|room| bytes as u64 <= room)
    }

    /// En cas d'échec, garder les lectures vérifiées et réessayer au lot suivant.
    pub(super) fn remember(&mut self, id: u64, data: &[u8]) {
        if !self.writes_suspended && self.fits(data.len()) && self.put(id, data).is_err() {
            self.writes_suspended = true;
            eprintln!("[Textures] Écriture impossible, les autres niveaux du cache ×2 restent disponibles.");
        }
    }

    fn put(&mut self, id: u64, data: &[u8]) -> io::Result<()> {
        let len = HEADER + data.len() as u64;
        if self.entries.contains_key(&id) {
            self.remove(id)?;
        }
        let path = self.path(id);
        let file = File::create_new(&path)?;
        let mut write = || -> io::Result<()> {
            self.reserve(len)?;
            let mut f = &file;
            f.write_all(MAGIC)?;
            f.write_all(&id.to_le_bytes())?;
            f.write_all(&fingerprint((id, data)).to_le_bytes())?;
            f.write_all(data)?;
            f.flush()
        };
        if let Err(e) = write() {
            drop(file);
            let _ = fs::remove_file(path);
            return Err(e);
        }
        self.entries.insert(id, (len, SystemTime::now()));
        self.size += len;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::dds::DdsFormat;

    #[test]
    fn a_replacement_at_the_same_path_invalidates_the_cache() {
        let image = |a, b| DdsImage::from_levels(DdsFormat::Bc1, vec![(8, 8, vec![a; 32]), (4, 4, vec![b; 8])], false);
        let baseline = key("sol/a.dds", &image(1, 2));
        assert_eq!(baseline, key(r"SOL\A.DDS", &image(1, 2)));
        assert_ne!(full_key(baseline), baseline);
        assert_ne!(detail_key(baseline), baseline);
        assert_ne!(detail_key(baseline), full_key(baseline));
        assert_ne!(detail_key(baseline), detail_key(key("sol/a.dds", &image(1, 3))));
        assert_ne!(full_key(baseline), full_key(key("sol/a.dds", &image(0, 2))));
        assert_ne!(baseline, key("sol/b.dds", &image(1, 2)));
        assert_ne!(baseline, key("sol/a.dds", &image(0, 2)));
        assert_ne!(baseline, key("sol/a.dds", &image(1, 3)));
    }

    #[test]
    fn a_hit_spares_the_oldest_entry_and_damage_causes_a_miss() -> io::Result<()> {
        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("rengine-cache-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir)?;
        {
            let mut c = Cache::open(&dir, 2 * (HEADER + 8))?;
            assert!(Cache::open(&dir, 100).is_err());
            assert!(c.fits((HEADER + 16) as usize));
            assert!(!c.fits((HEADER + 17) as usize));
            c.put(1, &[7; 8])?;
            c.put(2, &[8; 8])?;
            // Forcer un ordre strict, même sur disque à horloge grossière.
            c.entries.get_mut(&1).unwrap().1 = SystemTime::UNIX_EPOCH;
            c.entries.get_mut(&2).unwrap().1 = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1);
            assert_eq!(c.get(1, 8), Some(vec![7; 8]));
            c.put(3, &[])?;
            assert!(c.get(2, 8).is_none());
            assert!(c.get(1, 32).is_none());
            assert!(c.put(4, &[0; 99]).is_err());
        }
        {
            let mut c = Cache::open(&dir, 2 * (HEADER + 8))?;
            assert_eq!(c.get(3, 8), Some(vec![]));
            assert_eq!(c.get(1, 8), Some(vec![7; 8]));
            let mut bytes = fs::read(c.path(1))?;
            bytes[HEADER as usize] ^= 1;
            fs::write(c.path(1), &bytes)?;
            assert!(c.get(1, 8).is_none());
            fs::write(c.path(1), &bytes[..26])?;
            assert!(c.get(1, 8).is_none());
            c.put(1, &[9; 8])?;
            assert_eq!(c.get(1, 8), Some(vec![9; 8]));
            fs::write(c.path(4), b"autre fichier")?;
            c.remember(4, &[0; 8]);
            c.remember(5, &[]);
            assert_eq!(c.get(1, 8), Some(vec![9; 8]));
            assert!(!c.path(5).exists());
            assert_eq!(fs::read(c.path(4))?, b"autre fichier");
        }
        // Un refus attendu pour une entrée trop grande ne suspend pas les suivantes.
        let mut c = Cache::open(&dir, 1024)?;
        c.remember(6, &[0; 1024]);
        c.remember(5, &[]);
        assert!(!c.path(6).exists());
        assert_eq!(c.get(5, 8), Some(vec![]));
        drop(c);
        fs::remove_dir_all(dir)
    }
}
