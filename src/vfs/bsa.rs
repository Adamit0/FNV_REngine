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
use std::io::{self, Read};
use std::path::Path;

use flate2::bufread::ZlibDecoder;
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

    /// Les enregistrements des dossiers et des fichiers occupent tous 16 octets.
    fn records(&mut self, count: u32) -> io::Result<&'a [[u8; 16]]> {
        let len = (count as usize).checked_mul(16).ok_or_else(|| eof("table BSA trop grande"))?;
        Ok(self.take(len)?.as_chunks::<16>().0)
    }

    fn index(&mut self, path: &Path, folders: u32, files: u32, name_bytes: u32) -> io::Result<HashMap<String, FileRecord>> {
        // Les noms de fichiers viennent après tous les dossiers. Garder une vue
        // par dossier jusque-là, sans recopier son nom pour chaque fichier.
        let directory = self.records(folders)?;
        let mut blocks = Vec::with_capacity(directory.len());
        let mut count = 0;
        for folder in directory {
            // Le nombre suit le hash. L'ordre des blocs prime sur les offsets.
            let size = Reader::new(&folder[8..]).read_u32()?;
            let name = self.read_bzstring()?;
            let records = self.records(size)?;
            count += records.len();
            blocks.push((name, records));
        }
        let names = self.take(name_bytes as usize)?;
        let mut names = names.split(|&b| b == 0).filter(|c| !c.is_empty());
        let mut index = HashMap::with_capacity(count);
        for (folder, records) in blocks {
            for record in records {
                let mut fields = Reader::new(&record[8..]);
                let size = fields.read_u32()?;
                let offset = fields.read_u32()?;
                let name = names.next().ok_or_else(|| invalid(format!(
                    "{} : bloc de noms trop court pour {} fichiers", path.display(), files
                )))?;
                index.insert(file_key(&folder, name), FileRecord { size, offset });
            }
        }
        Ok(index)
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

/// Normalise un chemin pour la table de lookup : minuscules et antislashs, comme dans l'archive.
pub fn normalize_path(path: &str) -> String {
    path.trim_start_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

/// Le cas habituel tient dans l'unique chaîne de la table. Pour les autres
/// écritures, garder la même normalisation que lors d'une recherche.
fn file_key(folder: &str, name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    let mut path = String::with_capacity(folder.len() + 1 + name.len());
    path.push_str(folder);
    path.push('\\');
    path.push_str(&name);
    if path.is_ascii() && !path.starts_with('\\') && !path.contains('/') {
        path.make_ascii_lowercase();
        path
    } else {
        normalize_path(&path)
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

        let files = r.index(&path, folder_count, file_count, total_file_name_len)?;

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
        let record = *self
            .files
            .get(normalized_path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("absent de {} : {}", self.name, normalized_path)))?;

        let start = record.offset as usize;
        if start > self.mmap.len() {
            return Err(invalid(format!("{} : offset {} hors archive", self.name, start)));
        }
        // La taille inclut le nom embarqué et le mot de taille décompressée.
        // Aucun des deux ne doit emprunter des octets à l'entrée suivante.
        let size = (record.size & !SIZE_COMPRESSION_TOGGLE) as usize;
        let block = self.mmap[start..].get(..size).ok_or_else(|| eof("bloc hors archive"))?;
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
            return Ok(block[r.pos..].to_vec());
        }

        // Bloc compressé : 4 octets de taille décompressée, puis un flux zlib.
        let original_size = r.read_u32()? as usize;
        let compressed = &block[r.pos..];

        inflate(compressed, original_size)
    }

    /// Itère sur tous les chemins indexés (exploration / débogage).
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(|s| s.as_str())
    }
}

/// Le bloc est déjà en mémoire. Le donner tel quel au décodeur, sans
/// second tampon. Une taille erronée ne doit pas faire réserver des gigaoctets
/// avant la première lecture, ni tronquer une image plus grande que prévu.
fn inflate(compressed: &[u8], original_size: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(original_size.min(16 << 20));
    ZlibDecoder::new(compressed).read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_names_and_size_words_stop_at_the_end_of_each_record() {
        // Les octets de l'entrée suivante existent bien dans l'archive.
        let mut bytes = memmap2::MmapMut::map_anon(8).unwrap();
        bytes.copy_from_slice(b"\x03nom\x01\0\0\0");
        let mut archive = BsaArchive {
            name: "test".into(), file_count: 1, folder_count: 1,
            archive_flags: FLAG_EMBED_FILE_NAMES,
            files: HashMap::new(), mmap: bytes.make_read_only().unwrap(),
        };
        let mut read = |size| {
            archive.files.insert("a".into(), FileRecord { size, offset: 0 });
            archive.extract("a")
        };
        assert_eq!(read(5).unwrap(), b"\x01");
        assert!(read(4).unwrap().is_empty());
        for size in 0..4 {
            assert_eq!(read(size).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
            assert_eq!(read((4 + size) | SIZE_COMPRESSION_TOGGLE).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        }
    }

    #[test]
    fn compressed_entries_keep_the_first_stream_even_with_an_inexact_size() {
        use std::io::Write;
        let mut zip = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        zip.write_all(b"le premier bloc").unwrap();
        let data = zip.finish().unwrap();
        // Nom dans le bloc, taille et flux, entre deux autres entrées.
        let mut bytes = memmap2::MmapMut::map_anon(4 + 8 + data.len() + 4).unwrap();
        bytes[..12].copy_from_slice(b"prev\x03nom\x0f\0\0\0");
        bytes[12..12 + data.len()].copy_from_slice(&data);
        bytes[12 + data.len()..].copy_from_slice(b"next");
        let archive = BsaArchive {
            name: "test".into(), file_count: 2, folder_count: 1,
            archive_flags: FLAG_EMBED_FILE_NAMES | FLAG_COMPRESSED,
            files: HashMap::from([
                ("a".into(), FileRecord { size: 8 + data.len() as u32, offset: 4 }),
                ("b".into(), FileRecord { size: 13 + data.len() as u32, offset: 4 }),
            ]),
            mmap: bytes.make_read_only().unwrap(),
        };
        assert_eq!(archive.extract("a").unwrap(), b"le premier bloc");
        assert_eq!(archive.extract("b").unwrap_err().kind(), io::ErrorKind::UnexpectedEof);

        let joined = [data.as_slice(), data.as_slice()].concat();
        for size in [0, 3, 15, 20, u32::MAX as usize] {
            assert_eq!(inflate(&joined, size).unwrap(), b"le premier bloc");
        }
        assert!(inflate(b"pas un flux", 16).is_err());
    }

    #[test]
    fn folder_views_keep_name_order_and_the_last_duplicate() {
        let mut data = Vec::new();
        let record = |n: u32, offset: u32| [0, 0, n, offset].map(u32::to_le_bytes).concat();
        for n in [2, 0, 1] {
            data.extend(record(n, 0));
        }
        data.extend(b"\x04AbC\0");
        data.extend(record(10, 100));
        data.extend(record(20, 200));
        data.extend(b"\x01\0\x08/ABc/XY\0");
        data.extend(record(30, 300));
        let names = b"XY/A.DDS\0\0B.DDS\0a.dds";
        data.extend(names);

        let read = |data: &[u8]| Reader::new(data).index(Path::new("test"), 3, 3, names.len() as u32);
        let files = read(&data).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files["abc\\xy\\a.dds"].offset, 300);
        assert_eq!(files["abc\\b.dds"].size, 20);
        assert_eq!(file_key("", "/ÉTÉ.nif".as_bytes()), "été.nif");
        assert_eq!(file_key("D", b"\xff.TXT"), "d\\\u{FFFD}.txt");
        for len in 0..data.len() {
            assert_eq!(read(&data[..len]).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        }
    }
}
