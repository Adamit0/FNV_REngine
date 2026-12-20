//! Diagnostic en lecture seule. L'indice 0 désigne les fichiers libres, puis
//! viennent les archives dans l'ordre où le VFS les consulte.

use super::{VirtualFileSystem, normalize_path};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::io::{self, BufWriter, Write};
use std::time::Instant;

type Entry<'a> = (&'a str, usize);

/// Chaîne JSON utilisable aussi dans une balise script. Échapper le '<'
/// empêche un nom de fichier de fermer prématurément cette balise.
fn json_string(out: &mut impl Write, value: &str) -> io::Result<()> {
    if value.contains('<') {
        let escaped = serde_json::to_string(value)?.replace('<', r"\u003c");
        out.write_all(escaped.as_bytes())
    } else {
        Ok(serde_json::to_writer(out, value)?)
    }
}

impl VirtualFileSystem {
    fn source_name(&self, index: usize) -> &str {
        match index {
            0 => "Fichiers libres",
            i => &self.archives[i - 1].name,
        }
    }

    /// Chemin exact : une recherche par table, sans balayer tout le VFS.
    fn versions<'a>(&self, key: &'a str) -> Vec<Entry<'a>> {
        let mut hits = Vec::new();
        if self.loose_files.contains_key(key) {
            hits.push((key, 0));
        }
        for (i, archive) in self.archives.iter().enumerate() {
            if archive.contains(key) {
                hits.push((key, i + 1));
            }
        }
        hits
    }

    /// Le tri par (chemin, rang) rapproche toutes les versions d'un même
    /// fichier, la plus prioritaire en tête. Les chemins restent empruntés.
    fn matching_entries(&self, needle: &str) -> Vec<Entry<'_>> {
        let loose = self.loose_files.keys().map(|path| (path.as_str(), 0));
        let packed = self
            .archives
            .iter()
            .enumerate()
            .flat_map(|(i, archive)| archive.paths().map(move |path| (path, i + 1)));
        let mut hits: Vec<_> = loose
            .chain(packed)
            .filter(|(path, _)| path.contains(needle))
            .collect();
        hits.sort_unstable();
        hits
    }

    /// Lire exactement la version indiquée, même si une autre la masque.
    /// La taille et le condensat portent sur les octets décompressés.
    fn fingerprint(&self, (path, rank): Entry<'_>) -> io::Result<(u64, String)> {
        let mut digest = Sha256::new();
        let size = if rank == 0 {
            let mut file = std::fs::File::open(&self.loose_files[path])?;
            io::copy(&mut file, &mut digest)?
        } else {
            let mut size = 0;
            self.archives[rank - 1].read_chunks(path, |bytes| {
                digest.update(bytes);
                size += bytes.len() as u64;
            })?;
            size
        };
        Ok((size, format!("{:x}", digest.finalize())))
    }

    /// Une case par version de chaque ligne. Le traitement par lots conserve
    /// l'ordre de l'index et borne le nombre d'empreintes gardées en mémoire.
    fn write_fingerprints(&self, out: &mut impl Write, hits: &[Entry<'_>]) -> io::Result<()> {
        let mut previous = None;
        let mut failed = 0;
        let mut progress = Instant::now();
        let mut done = 0;
        out.write_all(b",\"sha256\":[")?;
        for batch in hits.chunks(1024) {
            let results: Vec<_> = batch
                .par_iter()
                .map(|&item| self.fingerprint(item))
                .collect();
            for (&(path, rank), result) in batch.iter().zip(results) {
                match previous {
                    None => out.write_all(b"[")?,
                    Some(p) if p == path => out.write_all(b",")?,
                    Some(_) => out.write_all(b"],\n[")?,
                }
                previous = Some(path);
                match result {
                    Ok(pair) => serde_json::to_writer(&mut *out, &pair)?,
                    Err(err) => {
                        if failed < 10 {
                            eprintln!(
                                "[Audit] {path} ({}) illisible : {err}",
                                self.source_name(rank)
                            );
                        }
                        failed += 1;
                        out.write_all(b"null")?;
                    }
                }
            }
            done += batch.len();
            if progress.elapsed().as_secs() >= 2 {
                eprintln!("[Audit] {done}/{} versions traitées.", hits.len());
                progress = Instant::now();
            }
        }
        if previous.is_some() {
            out.write_all(b"]")?;
        }
        out.write_all(b"]")?;
        eprintln!(
            "[Audit] {} empreinte(s) SHA-256, {failed} version(s) illisible(s).",
            done - failed
        );
        Ok(())
    }

    /// Écrit une ligne [chemin, priorité, ...] par ressource, sans inclure les
    /// contenus ni exposer le chemin d'installation. La page embarque le même
    /// inventaire que l'export JSON, même quand le motif ne donne aucun résultat.
    pub fn write_audit(
        &self,
        file: impl Write,
        needle: &str,
        html: bool,
        with_content: bool,
    ) -> io::Result<(usize, usize)> {
        let (before, after) = if html {
            include_str!("inspect.html")
                .split_once("<!-- INVENTORY -->")
                .expect("emplacement de l'inventaire dans le modèle")
        } else {
            ("", "\n")
        };
        let key = normalize_path(needle);
        let key = key.strip_prefix("data\\").unwrap_or(&key);
        let mut out = BufWriter::new(file);
        write!(
            out,
            "{before}{{\"version\":1,\"filtered\":{},\"sources\":[",
            !key.is_empty()
        )?;
        for i in 0..=self.archives.len() {
            if i != 0 {
                out.write_all(b",")?;
            }
            json_string(&mut out, self.source_name(i))?;
        }
        out.write_all(b"],\"rows\":[")?;
        let hits = self.matching_entries(key);
        let (mut paths, mut overlaps) = (0, 0);
        for group in hits.chunk_by(|a, b| a.0 == b.0) {
            if paths != 0 {
                out.write_all(b",")?;
            }
            out.write_all(b"\n[")?;
            json_string(&mut out, group[0].0)?;
            for (_, rank) in group {
                write!(out, ",{rank}")?;
            }
            out.write_all(b"]")?;
            paths += 1;
            overlaps += usize::from(group.len() > 1);
        }
        out.write_all(b"]")?;
        if !self.unavailable.is_empty() {
            out.write_all(b",\"unavailable\":[")?;
            for (i, name) in self.unavailable.iter().enumerate() {
                if i != 0 {
                    out.write_all(b",")?;
                }
                json_string(&mut out, name)?;
            }
            out.write_all(b"]")?;
        }
        if self.scan_errors != 0 {
            eprintln!(
                "[Audit] Inventaire incomplet, {} erreur(s) de parcours.",
                self.scan_errors
            );
            write!(out, ",\"scanErrors\":{}", self.scan_errors)?;
        }
        if with_content {
            self.write_fingerprints(&mut out, &hits)?;
        }
        write!(out, "}}{after}")?;
        out.flush()?;
        Ok((paths, overlaps))
    }

    /// Même réponse pour le terminal et la console en jeu.
    pub fn explain(&self, query: &str) -> String {
        const LIMIT: usize = 12;
        let key = normalize_path(query);
        let key = key.strip_prefix("data\\").unwrap_or(&key);
        if key.is_empty() {
            return "Indiquez un chemin ou un motif.".into();
        }
        let mut hits = self.versions(key);
        if hits.is_empty() {
            hits = self.matching_entries(key);
        }
        if hits.is_empty() {
            return format!("Aucune ressource trouvée pour « {query} ».");
        }

        let mut lines = Vec::new();
        let mut groups = hits.chunk_by(|a, b| a.0 == b.0);
        for group in groups.by_ref().take(LIMIT) {
            let (path, first) = group[0];
            lines.push(path.to_string());
            lines.push(format!("  Retenu : {}", self.source_name(first)));
            for &(_, other) in &group[1..] {
                lines.push(format!("  Masqué : {}", self.source_name(other)));
            }
        }
        let rest = groups.count();
        if rest > 0 {
            lines.push(format!(
                "… et {rest} autre(s) chemin(s). Précisez le motif."
            ));
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// BSA 104 d'un seul octet utile, à l'adresse Art\A.dds.
    fn archive(pixel: u8) -> Vec<u8> {
        let mut bytes = b"BSA\0".to_vec();
        // En-tête, puis dossier. L'offset de dossier inclut le bloc des noms.
        for n in [104u32, 36, 3, 1, 1, 4, 6, 0, 0, 0, 1, 58] {
            bytes.extend(n.to_le_bytes());
        }
        bytes.extend(b"\x04Art\0");
        for n in [0u32, 0, 1, 79] {
            bytes.extend(n.to_le_bytes());
        }
        bytes.extend(b"A.dds\0");
        bytes.push(pixel);
        bytes
    }

    fn compressed(content: &[u8], declared: u32, cut: usize) -> Vec<u8> {
        use flate2::{Compression, write::ZlibEncoder};
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(content).unwrap();
        let mut payload = declared.to_le_bytes().to_vec();
        payload.extend(encoder.finish().unwrap());
        payload.truncate(payload.len() - cut);
        let mut bytes = archive(0);
        bytes.pop();
        bytes[12] |= 4;
        bytes[65..69].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend(payload);
        bytes
    }

    #[test]
    fn rejects_incomplete_or_inconsistent_payloads() {
        let dir = std::env::temp_dir().join(format!("fnv-payload-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("Test.bsa");
        let read = |bytes: Vec<u8>| {
            fs::write(&path, bytes).unwrap();
            VirtualFileSystem::mount(&dir).unwrap().read("art/a.dds")
        };
        for size in [0, 1, 32767, 32768, 32769, 131072, 131073] {
            let input = vec![b'x'; size as usize];
            assert_eq!(read(compressed(&input, size, 0)).unwrap(), input);
        }
        let mut embedded = archive(10);
        embedded[13] |= 1; // Nom embarqué plus long que le bloc.
        let rejected = [
            compressed(b"ABCDEF", 6, 2),
            compressed(b"ABCDEF", 6, 8),
            compressed(b"ABCDEF", 3, 0),
            compressed(b"ABCDEF", 9, 0),
            embedded,
        ]
        .map(|bytes| read(bytes).is_err());
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(rejected, [true; 5]);
    }

    #[test]
    fn reported_priority_matches_what_the_vfs_reads() {
        let dir = std::env::temp_dir().join(format!("fnv-priority-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for (name, pixel) in [("A.bsa", 1), ("B.bsa", 2)] {
            fs::write(dir.join(name), archive(pixel)).unwrap();
        }
        let mut vfs = VirtualFileSystem::mount(&dir).unwrap();
        let key = r"art\a.dds";
        assert_eq!(vfs.read(key).unwrap(), [2]);
        assert_eq!(
            vfs.explain("a.dds"),
            format!("{key}\n  Retenu : B.bsa\n  Masqué : A.bsa")
        );
        let file = dir.join("libre.dds");
        fs::write(&file, [3]).unwrap();
        vfs.loose_files.insert(key.into(), file);
        assert_eq!(vfs.read(key).unwrap(), [3]);
        assert_eq!(
            vfs.explain("ART/A.DDS"),
            format!("{key}\n  Retenu : Fichiers libres\n  Masqué : B.bsa\n  Masqué : A.bsa")
        );
        let mut report = Vec::new();
        assert_eq!(
            vfs.write_audit(&mut report, "", false, false).unwrap(),
            (1, 1)
        );
        let json: serde_json::Value = serde_json::from_slice(&report).unwrap();
        assert_eq!(
            json["sources"],
            serde_json::json!(["Fichiers libres", "B.bsa", "A.bsa"])
        );
        assert_eq!(json["rows"], serde_json::json!([[key, 0, 1, 2]]));
        drop(vfs);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checks_every_version_and_keeps_unreadable_entries_distinct() {
        let dir = std::env::temp_dir().join(format!("fnv-digests-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("Art")).unwrap();
        let loose = dir.join("Art/A.dds");
        fs::write(&loose, b"abc").unwrap();
        fs::write(dir.join("A.bsa"), compressed(b"abc", 3, 0)).unwrap();
        fs::write(dir.join("B.bsa"), compressed(b"abc", 3, 2)).unwrap();
        fs::write(dir.join("Ignorée.bsa"), b"invalide").unwrap();
        let vfs = VirtualFileSystem::mount(&dir).unwrap();
        let audit = |needle, content| {
            let mut report = Vec::new();
            vfs.write_audit(&mut report, needle, false, content)
                .unwrap();
            serde_json::from_slice::<serde_json::Value>(&report).unwrap()
        };
        let fast = audit("", false);
        let full = audit("", true);
        assert!(fast.get("sha256").is_none());
        assert_eq!(fast["rows"], full["rows"]);
        assert_eq!(full["unavailable"], serde_json::json!(["Ignorée.bsa"]));
        assert_eq!(full["rows"], serde_json::json!([[r"art\a.dds", 0, 1, 2]]));
        let abc = serde_json::json!([
            3,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        ]);
        assert_eq!(full["sha256"], serde_json::json!([[abc, null, abc]]));
        fs::write(&loose, b"abd").unwrap();
        let changed = audit("Art/", true);
        assert_ne!(changed["sha256"][0][0], abc);
        assert_eq!(changed["sha256"][0][2], abc);
        fs::remove_file(&loose).unwrap();
        assert_eq!(
            audit("", true)["sha256"],
            serde_json::json!([[null, null, abc]])
        );
        assert_eq!(audit("autre", true)["sha256"], serde_json::json!([]));
        drop(vfs);
        fs::remove_dir_all(&dir).unwrap();
    }

    fn loose_only() -> VirtualFileSystem {
        VirtualFileSystem {
            archives: Vec::new(),
            loose_files: (0..15)
                .map(|i| (format!("textures\\porte {i:02}.dds"), "inutilisé".into()))
                .collect(),
            data_path: "Data".into(),
            unavailable: Vec::new(),
            scan_errors: 0,
        }
    }

    #[test]
    fn filenames_remain_data_in_json_and_html() {
        let mut encoded = Vec::new();
        let name = "É\"\\<test>\n\t\0</script>";
        json_string(&mut encoded, name).unwrap();
        assert!(!encoded.contains(&b'<'));
        assert_eq!(serde_json::from_slice::<String>(&encoded).unwrap(), name);
        let mut vfs = loose_only();
        vfs.unavailable.push(name.into());
        vfs.scan_errors = 1;
        encoded.clear();
        vfs.write_audit(&mut encoded, "absent", true, true).unwrap();
        let html = String::from_utf8(encoded).unwrap();
        assert!(!html.contains(name));
        assert!(html.contains(r#""scanErrors":1"#));
        assert!(html.contains(r#"\u003c/script>"#));
    }

    #[test]
    fn reports_an_incomplete_write() {
        let mut too_small = [0u8; 4];
        let result = loose_only().write_audit(&mut too_small[..], "", false, false);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WriteZero);
    }

    #[test]
    fn empty_and_filtered_reports_are_deterministic() {
        let vfs = loose_only();
        let mut buffer = Vec::new();
        assert_eq!(
            vfs.write_audit(&mut buffer, "inconnu", false, false)
                .unwrap(),
            (0, 0)
        );
        assert!(buffer.ends_with(b"\"rows\":[]}\n"));
        buffer.clear();
        assert_eq!(
            vfs.write_audit(&mut buffer, "DATA/Textures/porte 1", false, false)
                .unwrap(),
            (5, 0)
        );
        let mut html = Vec::new();
        vfs.write_audit(&mut html, "textures/porte 1", true, false)
            .unwrap();
        let data = std::str::from_utf8(&buffer).unwrap().trim();
        assert!(std::str::from_utf8(&html).unwrap().contains(data));
    }

    #[test]
    fn prioritizes_an_exact_path_over_partial_matches() {
        let mut vfs = loose_only();
        vfs.loose_files
            .insert("textures\\porte 03.dds.bak".into(), "copie".into());
        assert_eq!(
            vfs.explain("/DATA/Textures/PoRte 03.dds"),
            "textures\\porte 03.dds\n  Retenu : Fichiers libres"
        );
        assert!(vfs.explain("inconnu").contains("Aucune ressource"));
        assert!(vfs.explain("Data/").contains("Indiquez"));
    }

    #[test]
    fn shortens_broad_searches_by_path_in_sorted_order() {
        let answer = loose_only().explain("porte");
        assert!(answer.starts_with("textures\\porte 00.dds\n"));
        assert_eq!(answer.matches("Retenu").count(), 12);
        assert!(answer.contains("3 autre(s)"));
    }
}
