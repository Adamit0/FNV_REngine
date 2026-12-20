//! Contrôle d'une copie de Data. Les fichiers sur disque ne sont jamais
//! montés, décompressés ni transmis. Un fichier incomplet doit rester mesurable.

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::time::SystemTime;

/// Lecture séquentielle bornée, même pour une archive de plusieurs gigaoctets.
/// Ne pas valider un fichier dont la copie progresse pendant la lecture.
pub(super) fn file_digest(path: &Path) -> io::Result<(u64, String)> {
    let file = File::open(path)?;
    let before = file.metadata()?;
    let mut hash = Sha256::new();
    let reader = BufReader::with_capacity(128 * 1024, file);
    let size = io::copy(&mut reader.take(before.len().saturating_add(1)), &mut hash)?;
    let after = fs::metadata(path)?;
    if size != before.len()
        || size != after.len()
        || before.modified().ok() != after.modified().ok()
    {
        return Err(io::Error::other(
            "fichier modifié pendant la lecture, relancez après la copie",
        ));
    }
    Ok((size, format!("{:x}", hash.finalize())))
}

/// Le premier fichier peut encore être remplacé pendant la lecture du dernier.
/// Comparer aussi sa taille et sa date en fin de lot. Ces métadonnées restent locales.
#[derive(Debug, PartialEq)]
struct FileState {
    name: String,
    size: u64,
    modified: Option<SystemTime>,
}

fn snapshot(dir: &Path, complete: bool) -> io::Result<Vec<FileState>> {
    let mut files = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(prefix) = stack.pop() {
        let mut recognized = false;
        for entry in fs::read_dir(dir.join(&prefix))? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if !(kind.is_file() || complete && kind.is_dir()) {
                continue;
            }
            let archive = kind.is_file()
                && entry.path().extension().is_some_and(|ext| {
                    ["bsa", "esm", "esp", "nam"]
                        .iter()
                        .any(|suffix| ext.eq_ignore_ascii_case(suffix))
                });
            recognized |= archive;
            if !archive && !complete {
                continue;
            }
            let part = entry.file_name().into_string().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "nom de fichier non Unicode")
            })?;
            // '/' sert de séparateur dans le JSON, sur toutes les plateformes.
            let name = if prefix.is_empty() {
                part
            } else {
                format!("{prefix}/{part}")
            };
            let meta = entry.metadata()?;
            if kind.is_dir() {
                // Les jonctions NTFS peuvent reboucler ou sortir du dossier.
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        continue;
                    }
                }
                stack.push(name);
                continue;
            }
            files.push(FileState {
                name,
                size: meta.len(),
                modified: meta.modified().ok(),
            });
        }
        // Ne jamais parcourir un arbre sans rapport à la suite d'un glisser-déposer.
        if prefix.is_empty() && !recognized {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "aucun fichier BSA, ESM, ESP ou NAM à la racine du dossier",
            ));
        }
    }
    files.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

/// Type distinct des inventaires VFS. Une BSA recompressée peut avoir une
/// empreinte différente tout en fournissant exactement les mêmes ressources.
pub(crate) fn write_manifest(dir: &Path, destination: &Path, complete: bool) -> io::Result<usize> {
    if destination.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "choisissez un nouveau fichier JSON",
        ));
    }
    if complete {
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if parent.canonicalize()?.starts_with(dir.canonicalize()?) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "enregistrez le rapport hors de Data",
            ));
        }
    }
    let initial = snapshot(dir, complete)?;
    let mut files = Vec::with_capacity(initial.len());
    for (index, source) in initial.iter().enumerate() {
        eprintln!(
            "[Empreintes] {}/{}  {}",
            index + 1,
            initial.len(),
            source.name
        );
        let (size, sha) = file_digest(&dir.join(&source.name))?;
        files.push((&source.name, size, sha));
    }
    if snapshot(dir, complete)? != initial {
        return Err(io::Error::other(
            "fichiers modifiés pendant le contrôle, relancez après la copie",
        ));
    }
    let scope = if complete { "tree" } else { "files" };
    let data = serde_json::json!({"version": 1, "scope": scope, "files": files});
    let mut bytes = serde_json::to_vec(&data)?;
    bytes.push(b'\n');
    File::create_new(destination)?.write_all(&bytes)?;
    Ok(initial.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_copy_keeps_relative_paths_and_requires_an_external_report() {
        let root = std::env::temp_dir().join(format!("fnv-copy-{}", std::process::id()));
        let data = root.join("Data");
        let sub = data.join("Son").join("Forêt");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("vent.mp3"), b"b").unwrap();
        let out = root.join("controle.json");
        assert!(write_manifest(&data, &out, true).is_err());
        fs::write(data.join("Test.ESM"), b"plugin").unwrap();
        fs::write(data.join("vent.mp3"), b"a").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&data, sub.join("boucle")).unwrap();
        let inside = sub.join("interdit.json");
        assert!(write_manifest(&data, &inside, true).is_err());
        assert!(!inside.exists());
        assert_eq!(write_manifest(&data, &out, true).unwrap(), 3);
        let doc: serde_json::Value = serde_json::from_slice(&fs::read(out).unwrap()).unwrap();
        assert_eq!(doc["scope"], "tree");
        assert_eq!(doc["files"][0][0], "Son/Forêt/vent.mp3");
        assert_eq!(doc["files"][1][0], "Test.ESM");
        assert_eq!(doc["files"][2][0], "vent.mp3");
        assert_ne!(doc["files"][0][2], doc["files"][2][2]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn snapshot_detects_a_rewrite_with_the_same_name_and_size() {
        let root = std::env::temp_dir().join(format!("fnv-snapshot-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("mod.bsa");
        fs::write(&path, b"abc").unwrap();
        let initial = snapshot(&root, false).unwrap();
        fs::write(&path, b"def").unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        let earlier = initial[0].modified.unwrap() - std::time::Duration::from_secs(60);
        file.set_modified(earlier).unwrap();
        drop(file);
        assert_ne!(snapshot(&root, false).unwrap(), initial);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn transfer_check_reads_whole_files_without_mounting_or_overwriting() {
        let root = std::env::temp_dir().join(format!("fnv-manifest-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let output = root.join("controle.json");
        assert!(write_manifest(&root, &output, false).is_err());
        assert!(!output.exists());
        fs::create_dir(root.join("dossier.bsa")).unwrap();
        for name in [
            "A.BSA",
            "C.esp",
            "Z.NAM",
            "Été.esm",
            "secret.ini",
            "note.txt",
        ] {
            fs::write(root.join(name), b"abc").unwrap();
        }
        assert_eq!(write_manifest(&root, &output, false).unwrap(), 4);
        let bytes = fs::read(&output).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let files = data["files"].as_array().unwrap();
        assert_eq!(data["scope"], "files");
        assert_eq!(files.len(), 4);
        for (row, name) in files.iter().zip(["A.BSA", "C.esp", "Z.NAM", "Été.esm"]) {
            assert_eq!(
                row,
                &serde_json::json!([
                    name,
                    3,
                    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
                ])
            );
        }
        assert_eq!(
            write_manifest(&root, &output, false).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&output).unwrap(), bytes);
        fs::remove_dir_all(root).unwrap();
    }
}
