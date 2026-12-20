//! Sonde de dimensionnement, en lecture seule. Depuis une copie du dépôt,
//! lancer cargo run --release --example mesure_textures -- "chemin/vers/Data".
//! Ne transmettre que le bilan après « Bilan sans chemins ». Avant cette ligne, le VFS
//! affiche notamment le dossier de l'installation et les noms des archives montées.
//! Le coût d'une cellule se relève à part dans le moteur, avec --cell -13 -1 --radius 0 --bench 1.

#[allow(dead_code)]
#[path = "../src/formats/dds.rs"]
mod dds;
#[allow(dead_code)]
#[path = "../src/vfs/mod.rs"]
mod vfs;

use dds::DdsImage;
use image::imageops::{FilterType, resize};
use std::path::PathBuf;
use std::time::Instant;
use vfs::VirtualFileSystem;

#[cfg(target_os = "linux")]
const DEFAULT_ESM: &str = "FalloutNV.esm";

fn mib(n: u64) -> f64 {
    n as f64 / 1_048_576.0
}

fn interface(path: &str) -> bool {
    path.split('\\').any(|p| matches!(p, "interface" | "fonts" | "menus"))
}

// Un cube ne se résume pas à une face. Écarter aussi les volumes et les dimensions
// hors budget pour une lecture sur poste de jeu (jusqu'à 8192 × 8192 inclus).
fn within_budget(bytes: &[u8]) -> bool {
    if bytes.len() < 128 || !bytes.starts_with(b"DDS ") {
        return false;
    }
    let field = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    (1..=8192).contains(&field(12)) && (1..=8192).contains(&field(16)) && field(112) & 0x0020_fe00 == 0
}

/// Considérer uniquement les niveaux que sait envoyer le moteur 0.3.0.
/// Même avec une qualité basse, conserver au moins un niveau utilisable.
fn bytes_by_quality(image: &DdsImage) -> Option<[u64; 3]> {
    let mut levels = Vec::new();
    for i in 0..image.mip_count() {
        let (w, h, data) = image.mip(i as usize)?;
        if image.format.is_block_compressed() && (w % 4 != 0 || h % 4 != 0) {
            break;
        }
        levels.push(data.len() as u64);
    }
    let last = levels.len().checked_sub(1)?;
    Some([0, 1, 2].map(|skip| levels[skip.min(last)..].iter().sum()))
}

/// Même facteur sur les deux axes. Ne jamais réduire les fichiers déjà au plafond.
fn target(w: u32, h: u32, factor: u32) -> Option<(u32, u32)> {
    let side = w.max(h);
    let limit = factor * 1024;
    if side == 0 || side >= limit {
        return None;
    }
    let scaled = side.saturating_mul(factor).min(limit);
    let axis =
        |n: u32| ((u64::from(n) * u64::from(scaled) + u64::from(side) / 2) / u64::from(side)).max(1) as u32;
    Some((axis(w), axis(h)))
}

/// BC7 et BC5 occupent 16 octets par bloc de 4 × 4, même pour le dernier texel.
/// Un fichier DDS DX10 ajoute 148 octets. Ni index ni arrondi du système de fichiers.
fn cache_file(mut w: u32, mut h: u32) -> u64 {
    let mut bytes = 148;
    loop {
        bytes += u64::from(w.div_ceil(4)) * u64::from(h.div_ceil(4)) * 16;
        if w == 1 && h == 1 {
            return bytes;
        }
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
}

#[derive(Default)]
struct Budget {
    count: usize,
    bytes: u64,
    timings: [Vec<f64>; 4],
}

impl Budget {
    fn add(&mut self, factor: u32, dds: &DdsImage, path: &str, vfs: &VirtualFileSystem) {
        let Some((w, h)) = target(dds.width, dds.height, factor) else { return };
        self.bytes += cache_file(w, h);
        self.count += 1;
        // Au plus cinq premières images décodables par classe de taille. Une seule
        // à la fois. Le décodage et la lecture ne font pas partie du chronomètre.
        let group = match dds.width.max(dds.height) {
            0..=256 => 0,
            257..=512 => 1,
            513..=1024 => 2,
            _ => 3,
        };
        let times = &mut self.timings[group];
        if times.len() >= 5 {
            return;
        }
        let Ok(source) = vfs.read(path) else { return };
        let Ok(decoded) = image::load_from_memory(&source) else { return };
        let rgba = decoded.into_rgba8();
        let start = Instant::now();
        let buffer = resize(&rgba, w, h, FilterType::CatmullRom);
        std::hint::black_box(&buffer);
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }

    fn print(&mut self, factor: u32) {
        println!(
            "×{factor} jusqu’à {} px, {} fichiers, {:.1} Mio de cache estimés",
            1024 * factor,
            self.count,
            mib(self.bytes)
        );
        for (name, times) in ["≤256", "257–512", "513–1024", ">1024"].iter().zip(&mut self.timings) {
            if times.is_empty() {
                continue;
            }
            times.sort_by(f64::total_cmp);
            let n = times.len();
            let median = (times[(n - 1) / 2] + times[n / 2]) / 2.0;
            println!("  côté source {name} px, {n} essais, médiane {median:.2} ms/image");
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .or_else(|| std::env::var_os("FNV_DATA"))
        .map(PathBuf::from)
        .unwrap_or_else(vfs::default_data_path);
    let vfs = VirtualFileSystem::mount(path)?;
    let mut all = 0;
    let mut ui = 0;
    let mut skipped = 0;
    let mut normal = 0;
    let mut alpha = 0;
    let mut totals = [0u64; 3];
    let mut budgets = [Budget::default(), Budget::default()];
    for path in vfs.find(".dds") {
        if !path.ends_with(".dds") {
            continue;
        }
        all += 1;
        if interface(&path) {
            ui += 1;
            continue;
        }
        let loaded = vfs.read(&path).ok().filter(|bytes| within_budget(bytes)).and_then(dds::parse);
        let Some(dds) = loaded else {
            skipped += 1;
            continue;
        };
        let Some(sizes) = bytes_by_quality(&dds) else {
            skipped += 1;
            continue;
        };
        for (total, size) in totals.iter_mut().zip(sizes) {
            *total += size;
        }
        normal += usize::from(path.ends_with("_n.dds"));
        alpha += usize::from(dds.has_alpha);
        for (budget, factor) in budgets.iter_mut().zip([2, 4]) {
            budget.add(factor, &dds, &path, &vfs);
        }
    }
    if all == 0 {
        return Err("aucun DDS dans le dossier Data indiqué".into());
    }
    println!("--- Bilan sans chemins ---");
    println!(
        "{all} chemins DDS uniques, {ui} d’interface exclus, {skipped} hors format 2D, au-delà de 8192 px ou illisibles"
    );
    println!(
        "{} textures étudiées, dont {normal} normales par suffixe et {alpha} avec canal alpha utilisable",
        all - ui - skipped
    );
    println!(
        "Si toutes étaient résidentes, élevée {:.1} Mio, normale {:.1} Mio, basse {:.1} Mio",
        mib(totals[0]),
        mib(totals[1]),
        mib(totals[2])
    );
    println!("Référence CPU Catmull-Rom sur RGBA8, hors IA, EASU, mips, encodage et disque");
    let combined = budgets[0].bytes + budgets[1].bytes;
    budgets[0].print(2);
    budgets[1].print(4);
    println!("Deux caches indépendants, {:.1} Mio au total. Aucune image écrite.", mib(combined));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bounded_2d_headers_are_candidates() {
        let mut bytes = [0; 128];
        bytes[..4].copy_from_slice(b"DDS ");
        bytes[12..16].copy_from_slice(&8192u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&256u32.to_le_bytes());
        assert!(within_budget(&bytes));
        assert!(!within_budget(&bytes[..127]));
        for flags in [0x200u32, 0x200000] {
            bytes[112..116].copy_from_slice(&flags.to_le_bytes());
            assert!(!within_budget(&bytes));
        }
        bytes[112..116].fill(0);
        bytes[12] = 1;
        assert!(!within_budget(&bytes));
    }

    #[test]
    fn capped_targets_keep_their_shape_and_never_shrink() {
        assert_eq!(target(512, 256, 2), Some((1024, 512)));
        assert_eq!(target(1536, 768, 2), Some((2048, 1024)));
        assert_eq!(target(1024, 2048, 4), Some((2048, 4096)));
        assert_eq!(target(4096, 1024, 4), None);
        assert_eq!(target(1024, 2048, 2), None);
    }

    #[test]
    fn cache_includes_tiny_mips_header_and_edge_blocks() {
        assert_eq!(cache_file(1, 1), 148 + 16);
        assert_eq!(cache_file(5, 3), 148 + 16 * (2 + 1 + 1));
        assert_eq!(cache_file(8, 8), 148 + 16 * (4 + 1 + 1 + 1));
    }

    #[test]
    fn interface_is_excluded_by_directory_including_loose_files() {
        assert!(interface("textures\\interface\\main.dds"));
        assert!(interface("textures\\fonts\\glyph.dds"));
        assert!(interface("menus\\preview.dds"));
        assert!(!interface("textures\\landscape\\interface_rock.dds"));
    }

    #[test]
    fn tiny_levels_are_not_counted_as_resident() {
        use dds::DdsFormat;
        let sample = DdsImage::from_levels(
            DdsFormat::Bc1,
            vec![(8, 8, vec![0; 32]), (4, 4, vec![0; 8]), (2, 2, vec![0; 8]), (1, 1, vec![0; 8])],
            false,
        );
        assert_eq!(bytes_by_quality(&sample), Some([40, 8, 8]));
    }
}
