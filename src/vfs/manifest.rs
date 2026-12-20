//! Contrôle d'une copie de Data. Les fichiers sur disque ne sont jamais
//! montés, décompressés ni transmis. Un fichier incomplet doit rester mesurable.

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;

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

fn filenames(dir: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        if entry.path().extension().is_some_and(|ext| {
            ["bsa", "esm", "esp", "nam"]
                .iter()
                .any(|suffix| ext.eq_ignore_ascii_case(suffix))
        }) {
            let name = entry.file_name().into_string().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "nom de fichier non Unicode")
            })?;
            names.push(name);
        }
    }
    if names.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "aucun fichier BSA, ESM, ESP ou NAM à la racine du dossier",
        ));
    }
    names.sort_unstable();
    Ok(names)
}

/// Type distinct des inventaires VFS. Une BSA recompressée peut avoir une
/// empreinte différente tout en fournissant exactement les mêmes ressources.
pub(crate) fn write_manifest(dir: &Path, destination: &Path) -> io::Result<usize> {
    if destination.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "choisissez un nouveau fichier JSON",
        ));
    }
    let names = filenames(dir)?;
    let mut files = Vec::with_capacity(names.len());
    for (index, name) in names.iter().enumerate() {
        eprintln!("[Empreintes] {}/{}  {name}", index + 1, names.len());
        let (size, sha) = file_digest(&dir.join(name))?;
        files.push((name, size, sha));
    }
    if filenames(dir)? != names {
        return Err(io::Error::other(
            "liste des fichiers modifiée, relancez après la copie",
        ));
    }
    let data = serde_json::json!({"version": 1, "scope": "files", "files": files});
    let mut bytes = serde_json::to_vec(&data)?;
    bytes.push(b'\n');
    File::create_new(destination)?.write_all(&bytes)?;
    Ok(names.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_check_reads_whole_files_without_mounting_or_overwriting() {
        let root = std::env::temp_dir().join(format!("fnv-manifest-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let output = root.join("controle.json");
        assert!(write_manifest(&root, &output).is_err());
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
        assert_eq!(write_manifest(&root, &output).unwrap(), 4);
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
            write_manifest(&root, &output).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&output).unwrap(), bytes);
        fs::remove_dir_all(root).unwrap();
    }
}
