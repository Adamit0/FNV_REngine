//! Lecteur d'archives BSA (Bethesda Softworks Archive) version 104, celle de Fallout 3 et
//! Fallout New Vegas.
//!
//! L'archive est mappée en mémoire (`memmap2`) plutôt qu'ouverte comme un `File` classique.
//! Deux raisons :
//!
//! 1. `extract()` prend `&self` et est appelée depuis plusieurs threads rayon en même temps
//!    (cf. `render::world`). Avec un `File`, il fallait un `Mutex` autour du couple
//!    seek+read — ce qui sérialisait *toutes* les extractions et annulait une bonne partie du
//!    gain de la parallélisation. Un mapping mémoire se lit sans verrou.
//! 2. Ça évite une copie noyau -> userspace par fichier extrait : on décompresse (ou on copie)
//!    directement depuis les pages mappées.
//!
//! Le mapping est *paresseux* : mapper "Fallout - Meshes.bsa" (1 Go) ne consomme pas 1 Go de
//! RAM, seulement de l'espace d'adressage. Seules les pages réellement touchées sont chargées.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::Path;

use flate2::{Decompress, FlushDecompress, Status};
use memmap2::Mmap;

/// Les noms de dossiers sont stockés dans l'archive (toujours vrai pour FO3/FNV).
const FLAG_INCLUDE_DIRECTORY_NAMES: u32 = 0x1;
/// Les noms de fichiers sont stockés dans l'archive (idem).
const FLAG_INCLUDE_FILE_NAMES: u32 = 0x2;
/// Par défaut, les fichiers de cette archive sont compressés en zlib.
const FLAG_COMPRESSED: u32 = 0x4;
/// Chaque fichier est préfixé par son nom complet (rare, mais présent sur certaines archives de mods).
const FLAG_EMBED_FILE_NAMES: u32 = 0x100;
/// Bit de poids fort du champ "size" : inverse le réglage de compression par défaut de l'archive.
const SIZE_COMPRESSION_TOGGLE: u32 = 0x4000_0000;

/// Emplacement d'un fichier dans l'archive (offset absolu + taille brute, drapeau de
/// compression inclus dans le champ `size`).
#[derive(Debug, Clone, Copy)]
struct FileRecord {
    size: u32,
    offset: u32,
}

/// Une archive BSA montée. La table des fichiers est en RAM, les données restent mappées.
pub struct BsaArchive {
    pub name: String,
    pub file_count: u32,
    pub folder_count: u32,
    archive_flags: u32,
    files: HashMap<String, FileRecord>,
    mmap: Mmap,
}

impl std::fmt::Debug for BsaArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BsaArchive")
            .field("name", &self.name)
            .field("folder_count", &self.folder_count)
            .field("file_count", &self.file_count)
            .finish_non_exhaustive()
    }
}

/// Petit curseur de lecture séquentielle sur les octets mappés, avec bornes vérifiées.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| eof("dépassement de capacité sur l'offset"))?;
        if end > self.data.len() {
            return Err(eof("fin d'archive atteinte prématurément"));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u16(&mut self) -> io::Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> io::Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> io::Result<u64> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes(b.try_into().unwrap()))
    }

    /// bzstring : un octet de longueur (terminateur nul inclus dans le compte), puis les caractères.
    fn read_bzstring(&mut self) -> io::Result<Cow<'a, str>> {
        let len = self.take(1)?[0] as usize;
        let mut bytes = self.take(len)?;
        if bytes.last() == Some(&0) {
            bytes = &bytes[..bytes.len() - 1];
        }
        Ok(String::from_utf8_lossy(bytes))
    }
}

fn eof(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, msg.to_string())
}

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// Un flux tronqué peut livrer des octets avant sa fin. Seul StreamEnd
/// confirme la fin zlib, et la taille BSA doit correspondre au résultat.
/// Ne jamais réserver la taille déclarée par l'archive sans la vérifier.
fn inflate(data: &[u8], expected: u32, mut accept: impl FnMut(&[u8])) -> io::Result<()> {
    let mut decoder = Decompress::new(true);
    let mut buffer = [0; 32 * 1024];
    loop {
        let start = decoder.total_in();
        let before = decoder.total_out();
        let status = decoder.decompress(&data[start as usize..], &mut buffer, FlushDecompress::None)?;
        let total = decoder.total_out();
        if total > u64::from(expected) || (status == Status::StreamEnd && total != u64::from(expected)) {
            return Err(invalid(format!("taille BSA incohérente ({expected} octets annoncés, {total} lus)")));
        }
        accept(&buffer[..(total - before) as usize]);
        if status == Status::StreamEnd {
            return Ok(());
        }
        if decoder.total_in() == start && total == before {
            return Err(eof("flux zlib incomplet"));
        }
    }
}

/// Normalise un chemin pour la table de lookup : minuscules et antislashs, comme dans l'archive.
pub fn normalize_path(path: &str) -> String {
    path.trim_start_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

fn file_key(folder: &str, name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    let mut full_path = String::with_capacity(folder.len() + 1 + name.len());
    full_path.push_str(folder);
    full_path.push('\\');
    full_path.push_str(&name);

    // Dans le cas courant, les séparateurs sont déjà normalisés et la mise
    // en minuscules ASCII peut se faire directement dans la clé de l'index.
    if full_path.is_ascii() && !full_path.starts_with('\\') && !full_path.contains('/') {
        full_path.make_ascii_lowercase();
        full_path
    } else {
        normalize_path(&full_path)
    }
}

impl BsaArchive {
    pub fn open<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = File::open(&path)?;

        // SÛRETÉ : `Mmap::map` est `unsafe` car le mapping devient incohérent si un autre
        // processus tronque ou réécrit le fichier pendant qu'on le lit. Ici on mappe les
        // archives d'une installation de jeu en lecture seule, que rien ne modifie pendant
        // l'exécution — c'est l'usage attendu de l'API.
        let mmap = unsafe { Mmap::map(&file)? };

        let mut r = Reader::new(&mmap);

        if r.take(4)? != b"BSA\0" {
            return Err(invalid(format!("{} n'est pas une archive BSA valide", path.display())));
        }

        let version = r.read_u32()?;
        let folder_records_offset = r.read_u32()?;
        let archive_flags = r.read_u32()?;
        let folder_count = r.read_u32()?;
        let file_count = r.read_u32()?;
        let _total_folder_name_len = r.read_u32()?;
        let total_file_name_len = r.read_u32()?;
        let _file_flags = r.read_u16()?;
        let _padding = r.read_u16()?;

        if version != 104 {
            eprintln!(
                "[BSA] {} : version {} inhabituelle (Fallout NV utilise 104), lecture tentée quand même.",
                path.display(),
                version
            );
        }

        // Sans les noms, impossible de retrouver un fichier par son chemin : on ne sait
        // indexer que par hash, ce qu'on ne fait pas ici. Toutes les archives de FNV les ont.
        if archive_flags & FLAG_INCLUDE_DIRECTORY_NAMES == 0 || archive_flags & FLAG_INCLUDE_FILE_NAMES == 0 {
            return Err(invalid(format!(
                "{} ne stocke pas les noms de dossiers/fichiers (flags 0x{:X}) : non supporté",
                path.display(),
                archive_flags
            )));
        }

        // L'en-tête fait 36 octets ; `folder_records_offset` le confirme mais certaines archives
        // de mods mentent dessus, donc on ne s'en sert que s'il est plausible.
        r.pos = if folder_records_offset as usize >= 36 && (folder_records_offset as usize) < mmap.len() {
            folder_records_offset as usize
        } else {
            36
        };

        // 1. Enregistrements de dossiers : seul le nombre de fichiers par dossier nous sert,
        //    l'ordre séquentiel des blocs qui suivent fait foi pour le reste.
        const FOLDER_RECORD_SIZE: usize = 16; // hash (8), nombre (4), offset (4)
        let table_size = (folder_count as usize)
            .checked_mul(FOLDER_RECORD_SIZE)
            .ok_or_else(|| eof("table de dossiers trop longue"))?;
        let (table, _) = r.take(table_size)?.as_chunks::<FOLDER_RECORD_SIZE>();

        // 2. Garder une seule vue par dossier sur les enregistrements mappés,
        // en attendant le bloc des noms. Chaque plage est vérifiée par take().
        const FILE_RECORD_SIZE: usize = 16; // hash (8), taille (4), offset (4)
        let mut folders = Vec::with_capacity(table.len());
        let mut record_count = 0;
        for entry in table {
            let count = Reader::new(&entry[8..]).read_u32()?;
            let folder_name = r.read_bzstring()?;
            let len = (count as usize)
                .checked_mul(FILE_RECORD_SIZE)
                .ok_or_else(|| eof("dépassement de capacité sur la taille du bloc de fichiers"))?;
            let (records, _) = r.take(len)?.as_chunks::<FILE_RECORD_SIZE>();
            folders.push((folder_name, records));
            record_count += records.len();
        }

        // 3. Bloc des noms de fichiers : chaînes terminées par \0, dans le même ordre.
        let name_block = r.take(total_file_name_len as usize)?;
        let mut files = HashMap::with_capacity(record_count);
        let mut names = name_block.split(|&b| b == 0).filter(|c| !c.is_empty());

        for (folder_name, records) in folders {
            for bytes in records {
                let mut record = Reader::new(bytes);
                let _hash = record.read_u64()?;
                let size = record.read_u32()?;
                let offset = record.read_u32()?;
                let Some(name) = names.next() else {
                    return Err(invalid(format!(
                        "{} : bloc de noms trop court pour {} fichiers",
                        path.display(),
                        file_count
                    )));
                };
                files.insert(file_key(&folder_name, name), FileRecord { size, offset });
            }
        }

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());

        Ok(Self {
            name,
            file_count,
            folder_count,
            archive_flags,
            files,
            mmap,
        })
    }

    /// `true` si l'archive contient ce chemin (déjà normalisé par `normalize_path`).
    pub fn contains(&self, normalized_path: &str) -> bool {
        self.files.contains_key(normalized_path)
    }

    /// Extrait un fichier (chemin type `meshes\architecture\porte.nif`), décompressé si besoin.
    /// `normalized_path` doit avoir été passé par `normalize_path`.
    pub fn extract(&self, normalized_path: &str) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        self.read_chunks(normalized_path, |bytes| out.extend_from_slice(bytes))?;
        Ok(out)
    }

    /// La lecture par blocs permet à l'audit de traiter de grandes ressources
    /// sans les conserver en mémoire. En cas d'erreur, ignorer le résultat partiel.
    pub(super) fn read_chunks(&self, normalized_path: &str, mut accept: impl FnMut(&[u8])) -> io::Result<()> {
        let record = *self
            .files
            .get(normalized_path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("absent de {} : {}", self.name, normalized_path)))?;

        let start = record.offset as usize;
        if start > self.mmap.len() {
            return Err(invalid(format!("{} : offset {} hors archive", self.name, start)));
        }
        // Le préfixe et la taille décompressée font partie du bloc. Les lire
        // uniquement à l'intérieur de celui-ci, jamais dans le fichier suivant.
        let stored_size = (record.size & !SIZE_COMPRESSION_TOGGLE) as usize;
        let block = Reader::new(&self.mmap[start..]).take(stored_size)?;
        let mut r = Reader::new(block);

        // Certaines archives préfixent chaque bloc de données par le nom complet du fichier.
        if self.archive_flags & FLAG_EMBED_FILE_NAMES != 0 {
            let len = r.take(1)?[0] as usize;
            r.take(len)?;
        }

        let default_compressed = self.archive_flags & FLAG_COMPRESSED != 0;
        let toggled = record.size & SIZE_COMPRESSION_TOGGLE != 0;
        let is_compressed = default_compressed ^ toggled;
        if !is_compressed {
            accept(&block[r.pos..]);
            return Ok(());
        }

        // Bloc compressé : 4 octets de taille décompressée, puis un flux zlib.
        let original_size = r.read_u32()?;
        inflate(&block[r.pos..], original_size, accept)
    }

    /// Itère sur tous les chemins indexés (exploration / débogage).
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(|s| s.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_keys_match_the_paths_used_for_lookup() {
        for folder in ["", "Textures", "ArT\\Sol", "/Dossier", "Étage/Été", "ΠΟΣ", "Bas/"] {
            for name in [b"Porte.DDS".as_slice(), b"/Nom", b"Sous/Objet", b"nom-\xff", "İris".as_bytes()] {
                let path = format!("{folder}\\{}", String::from_utf8_lossy(name));
                assert_eq!(file_key(folder, name), normalize_path(&path), "{path:?}");
            }
        }
    }
}
