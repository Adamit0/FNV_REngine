//! Les packs du joueur : des textures ou des modèles refaits, rangés hors du jeu installé.
//!
//! Chaque dossier de `REngine\\Packs` est un pack, tel qu'il sort de son archive : ses dossiers
//! `Textures` et `Meshes` peuvent être à sa racine ou un cran plus bas. Un pack passe avant les
//! fichiers du jeu. Quand deux packs refont le même fichier, le dernier par ordre alphabétique gagne.
//!
//! L'interface d'un pack est ignorée : les menus et l'affichage de tête haute restent ceux du jeu.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::index_loose_files;

/// Ce qu'un pack ne change pas.
const KEPT: &[&str] = &["textures\\interface\\", "interface\\", "menus\\"];

/// Les fichiers des packs de `dir`, le dernier pack gagnant.
pub(super) fn index(dir: &Path) -> HashMap<String, PathBuf> {
    let mut files = HashMap::new();
    for pack in folders(dir) {
        let name = pack.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut count = 0;
        for root in roots(&pack) {
            let found = index_loose_files(&root);
            let wanted = found.into_iter().filter(|(key, _)| !KEPT.iter().any(|kept| key.starts_with(kept)));
            files.extend(wanted.inspect(|_| count += 1));
        }
        match count {
            0 => eprintln!("[VFS] Pack « {name} » ignoré : ni dossier Textures, ni dossier Meshes."),
            _ => println!("[VFS] Pack « {name} » : {count} fichier(s)."),
        }
    }
    files
}

/// Là où un pack range ses `Textures` et ses `Meshes` : sa racine, sinon ses sous-dossiers.
fn roots(pack: &Path) -> Vec<PathBuf> {
    let holds = |dir: &PathBuf| {
        folders(dir).iter().filter_map(|child| child.file_name()).any(|name| {
            ["textures", "meshes"].iter().any(|kind| name.eq_ignore_ascii_case(kind))
        })
    };
    let pack = pack.to_path_buf();
    if holds(&pack) {
        return vec![pack];
    }
    folders(&pack).into_iter().filter(holds).collect()
}

/// Les sous-dossiers, par ordre alphabétique sans tenir compte de la casse.
fn folders(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut found: Vec<_> = entries.map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    // À casse près, deux noms peuvent coïncider. Le nom réel les départage.
    found.sort_by_cached_key(|path| {
        let name = path.file_name().unwrap_or_default();
        (name.to_string_lossy().to_lowercase(), name.to_owned())
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_and_file_variants_have_a_stable_order() -> std::io::Result<()> {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("fnv-pack-case-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let mut files = [
            ("bois", "Pin.dds", 1u8), ("bois", "pin.dds", 2),
            ("Bois", "pin.dds", 3), ("Arbres", "pin.dds", 4),
            ("Arbres", "mur.dds", 5),
        ];
        for order in ["direct", "inverse"] {
            let root = dir.join(order);
            for (pack, name, value) in files {
                let folder = root.join(pack).join("Textures");
                fs::create_dir_all(&folder)?;
                fs::write(folder.join(name), [value])?;
            }
            files.reverse();
            let found = index(&root);
            assert_eq!(found.len(), 2);
            // « bois » passe après « Bois ». Si le disque les confond, on lit le même fichier.
            assert_eq!(fs::read(&found["textures\\pin.dds"])?, fs::read(root.join("bois/Textures/Pin.dds"))?);
            assert_eq!(fs::read(&found["textures\\mur.dds"])?, [5]);
        }
        fs::remove_dir_all(dir)
    }

    #[test]
    fn the_last_pack_wins_and_the_interface_stays() {
        let dir = std::env::temp_dir().join(format!("fnv-packs-{}", std::process::id()));
        for file in [
            "a sols/Textures/Sol.dds", "a sols/Textures/Mur.dds", "a sols/Textures/Interface/Titre.dds",
            // Un cran plus bas, comme au sortir de son archive, et dans une autre casse.
            "B murs/Pack v2/textures/mur.DDS", "B murs/Pack v2/meshes/porte.nif", "B murs/lisez-moi.txt",
            "vide/images/photo.png",
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, []).unwrap();
        }
        let files = index(&dir);
        assert!(index(&dir.join("absent")).is_empty());
        let from = |key: &str| files.get(key).map(|p| p.strip_prefix(&dir).unwrap().components().next().unwrap().as_os_str().to_owned());
        assert_eq!(from("textures\\sol.dds").unwrap(), "a sols");
        assert_eq!(from("textures\\mur.dds").unwrap(), "B murs");
        assert_eq!(from("meshes\\porte.nif").unwrap(), "B murs");
        assert_eq!(files.len(), 3, "ni l'interface, ni la photo, ni la notice");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
