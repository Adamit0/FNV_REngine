//! Diagnostic en lecture seule. L'indice 0 désigne les fichiers libres, puis
//! viennent les archives dans l'ordre où le VFS les consulte.

use super::{VirtualFileSystem, normalize_path};
use std::io::{self, BufWriter, Write};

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

    /// Écrit une ligne [chemin, priorité, ...] par ressource, sans copier les
    /// contenus ni exposer le chemin d'installation. La page embarque le même
    /// inventaire que l'export JSON, même quand le motif ne donne aucun résultat.
    pub fn write_audit(
        &self,
        file: impl Write,
        needle: &str,
        html: bool,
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
        write!(out, "]}}{after}")?;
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
        assert_eq!(vfs.write_audit(&mut report, "", false).unwrap(), (1, 1));
        let json: serde_json::Value = serde_json::from_slice(&report).unwrap();
        assert_eq!(
            json["sources"],
            serde_json::json!(["Fichiers libres", "B.bsa", "A.bsa"])
        );
        assert_eq!(json["rows"], serde_json::json!([[key, 0, 1, 2]]));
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
        }
    }

    #[test]
    fn filenames_remain_data_in_json_and_html() {
        let mut encoded = Vec::new();
        let name = "É\"\\<test>\n\t\0</script>";
        json_string(&mut encoded, name).unwrap();
        assert!(!encoded.contains(&b'<'));
        assert_eq!(serde_json::from_slice::<String>(&encoded).unwrap(), name);
    }

    #[test]
    fn reports_an_incomplete_write() {
        let mut too_small = [0u8; 4];
        let result = loose_only().write_audit(&mut too_small[..], "", false);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WriteZero);
    }

    #[test]
    fn empty_and_filtered_reports_are_deterministic() {
        let vfs = loose_only();
        let mut buffer = Vec::new();
        assert_eq!(
            vfs.write_audit(&mut buffer, "inconnu", false).unwrap(),
            (0, 0)
        );
        assert!(buffer.ends_with(b"\"rows\":[]}\n"));
        buffer.clear();
        assert_eq!(
            vfs.write_audit(&mut buffer, "DATA/Textures/porte 1", false)
                .unwrap(),
            (5, 0)
        );
        let mut html = Vec::new();
        vfs.write_audit(&mut html, "textures/porte 1", true)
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
