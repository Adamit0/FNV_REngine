//! Le chargement d'une scène garde le chemin natif. Le calcul et le cache
//! disque vivent sur un seul fil. Une scène possède sa propre boîte de retour,
//! donc une texture en retard ne peut pas remplacer celle de la scène suivante.

use super::{PreparedTexture, TextureManager, cache, filter};
use crate::formats::dds::{DdsFormat, DdsImage};
use crate::formats::esm::CELL_SIZE;
use crate::render::{BlendMode, DrawGroup, Layer};
use crate::vfs::VirtualFileSystem;
use std::{
    collections::HashMap,
    sync::{
        Arc, Weak,
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError},
    },
    time::{Duration, Instant},
};

const MIB: usize = 1024 * 1024;
const BUDGET: usize = 128 * MIB;
type Ready = (String, Option<Upgrade>);
type Request = (Weak<Batch>, SyncSender<Ready>);

struct Upgrade {
    image: DdsImage,
    level: Vec<u8>,
    cost: usize,
}

struct Batch {
    source: Weak<VirtualFileSystem>,
    names: Vec<(String, u64)>,
    limit: u64,
    remaining: usize,
}

struct Scene {
    limit: u64,
    remaining: usize,
    pending: HashMap<String, u64>,
    cell: Option<(u16, i32, i32)>,
    active: Option<(Arc<Batch>, Receiver<Ready>)>,
}

#[derive(Default)]
pub(in crate::render) struct Loader {
    pub(in crate::render) next_mib: Option<u32>,
    /// Ce que `scene` applique, pour voir que le choix a changé depuis.
    mib: Option<u32>,
    scene: Option<Scene>,
    worker: Option<Sender<Request>>,
}

fn candidate(name: &str, image: &DdsImage) -> bool {
    let (name, _) = super::material_paths(name);
    if image.is_cube()
        || image.format != DdsFormat::Bc1
        || image.has_alpha
        || image.mip_count() < 4
        || ![image.width, image.height].into_iter().all(|v| (32..=1024).contains(&v) && v.is_multiple_of(32))
    {
        return false;
    }
    let path = crate::vfs::bsa::normalize_path(name);
    let Some(stem) = path.strip_suffix(".dds") else { return false };
    !path.contains(':')
        && !stem.split('\\').any(|c| matches!(c, "menus" | "interface" | "fonts" | "lod"))
        && !["_n", "_g", "_s", "_m", "_p", "_env"].iter().any(|suffix| stem.ends_with(suffix))
}

fn usable(g: &DrawGroup) -> bool {
    g.layer == Layer::Solid
        && matches!(g.blend, BlendMode::Opaque)
        && !g.unlit
        && !g.alpha_tested
        && g.particles.is_none()
        && g.cast.is_none()
        && g.visible_from == 0.
}

impl Loader {
    pub(super) fn stale(&self) -> bool {
        self.mib != self.next_mib
    }

    pub(super) fn clear(&mut self, supported: bool) {
        self.mib = self.next_mib;
        self.scene = self.next_mib.filter(|_| supported).map(|mib| Scene {
            limit: u64::from(mib) * MIB as u64,
            remaining: BUDGET,
            pending: HashMap::new(),
            cell: None,
            active: None,
        });
    }

    pub(super) fn offer(&mut self, key: &str, image: &DdsImage) {
        if let Some(scene) = &mut self.scene
            && candidate(key, image)
        {
            // Un nom et une empreinte suffisent. Garder les DDS de la carte
            // entière jusqu'à ce que le joueur les approche saturerait la RAM.
            scene.pending.insert(key.to_owned(), cache::key(super::material_paths(key).0, image));
            scene.cell = None;
        }
    }

    fn begin(&mut self, source: Option<&Arc<VirtualFileSystem>>, groups: &[DrawGroup], cache: &HashMap<String, Arc<wgpu::BindGroup>>, eye: [f32; 3], here: u16) {
        let (Some(scene), Some(source)) = (&mut self.scene, source) else { return };
        let grid = |v: f32| (v / CELL_SIZE).floor() as i32;
        let cell = (here, grid(eye[0]), grid(eye[1]));
        if scene.cell == Some(cell) {
            return;
        }
        scene.cell = Some(cell);
        // Couper la réponse précédente. Les noms non servis sont encore
        // en attente et seront classés depuis la nouvelle position.
        scene.active = None;
        if scene.pending.is_empty() || scene.remaining == 0 {
            return;
        }
        let mut uses = HashMap::new();
        for g in groups {
            let (valid, near) = uses.entry(Arc::as_ptr(&g.texture)).or_insert((true, f32::INFINITY));
            *valid &= usable(g);
            if *valid && g.location == here {
                for c in &g.clusters {
                    let d = crate::render::distance2(c.center, eye).sqrt() - c.radius;
                    *near = near.min(d.max(0.));
                }
            }
        }
        // Une cellule en diagonale suffit pour ne pas rater le coin opposé.
        let mut order = Vec::new();
        for (key, &id) in &scene.pending {
            if let Some(group) = cache.get(key)
                && let Some(&(true, d)) = uses.get(&Arc::as_ptr(group))
                && d <= CELL_SIZE * std::f32::consts::SQRT_2
            {
                order.push((d, (key.clone(), id)));
            }
        }
        if order.is_empty() {
            return;
        }
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        if self.worker.is_none() {
            let (tx, rx) = mpsc::channel::<Request>();
            if std::thread::Builder::new()
                .name("textures-x2".into())
                .spawn(move || {
                    for (request, reply) in rx {
                        if let Some(batch) = request.upgrade() {
                            run(batch, reply);
                        }
                    }
                })
                .is_err()
            {
                eprintln!("[Textures] Fil de préparation indisponible, qualité d’origine conservée.");
                self.scene = None;
                return;
            }
            self.worker = Some(tx);
        }
        let (reply, inbox) = mpsc::sync_channel(1);
        // La file ne retient ni les listes de textures des cellules déjà
        // quittées ni les archives d'une scène qui a été déchargée.
        let batch = Arc::new(Batch {
            names: order.into_iter().map(|(_, s)| s).collect(),
            source: Arc::downgrade(source),
            limit: scene.limit,
            remaining: scene.remaining,
        });
        if self.worker.as_ref().unwrap().send((Arc::downgrade(&batch), reply)).is_ok() {
            scene.active = Some((batch, inbox));
        } else {
            self.worker = None;
        }
    }
}

/// Les images les plus proches arrivent les premières. Le RGBA8 peut prendre
/// au plus la moitié du budget, niveaux distants compris. Un seul agrandissement
/// pèse donc au plus 4 Mio, même devant un mur qui occupe toute la vue.
fn full_cost(image: &DdsImage, remaining: usize) -> Option<usize> {
    let area = (image.width * image.height) as usize;
    if area > 512 * 512 || area == 0 {
        return None;
    }
    let mut cost = area * 16;
    for i in 0..image.mip_count() {
        let (w, h, _) = image.mip(i as usize)?;
        cost += (w * h * 4) as usize;
    }
    (cost <= remaining.saturating_sub(BUDGET / 2)).then_some(cost)
}

fn run(batch: Arc<Batch>, reply: SyncSender<Ready>) {
    let Some(source) = batch.source.upgrade() else { return };
    // Quand la scène abandonne sa référence, le fil de calcul est seul.
    let cancelled = || Arc::strong_count(&batch) == 1;
    let mut remaining = batch.remaining;
    let mut disk = crate::preferences::directory().and_then(|base| cache::Cache::open(&base, batch.limit).ok());
    if disk.is_none() {
        eprintln!("[Textures] Cache ×2 indisponible, calcul en mémoire seulement.");
    }
    let (mut hits, mut count, mut full, mut total) = (0, 0, 0, 0);
    let n = batch.names.len();
    for (name, id) in &batch.names {
        if cancelled() {
            return;
        }
        let image = source.read_texture(super::material_paths(name).0).ok().and_then(crate::formats::dds::parse);
        let Some(image) = image.filter(|img| candidate(name, img)) else { continue };
        let expected = (image.width * image.height * 2) as usize;
        if expected > remaining || cache::key(super::material_paths(name).0, &image) != *id {
            continue;
        }
        let mut cached = true;
        let mut load = |key, size, make: fn(&DdsImage) -> Option<Vec<u8>>| {
            if let Some(bytes) = disk.as_mut().and_then(|c| c.get(key, size)) {
                return bytes;
            }
            cached = false;
            let bytes = make(&image).unwrap_or_default();
            if !cancelled()
                && let Some(c) = &mut disk
                && c.put(key, &bytes).is_err()
            {
                eprintln!("[Textures] Écriture du cache ×2 impossible, poursuite en mémoire.");
                disk = None;
            }
            bytes
        };
        let level = load(*id, expected, filter::generate);
        if cancelled() {
            return;
        }
        let result = if !level.is_empty() {
            Some(Upgrade { image, cost: level.len(), level })
        } else if let Some(cost) = full_cost(&image, remaining) {
            // Une décision BC1 négative reste valide, même si le budget
            // de cette scène permet un deuxième essai sans recompression.
            let level = load(cache::full_key(*id), expected * 8, filter::direct);
            if level.is_empty() || cancelled() {
                None
            } else {
                filter::expand(&image).map(|image| Upgrade { image, level, cost })
            }
        } else {
            None
        };
        hits += usize::from(cached);
        if let Some(upgrade) = &result {
            remaining -= upgrade.cost;
            total += upgrade.cost;
            full += usize::from(upgrade.image.format == DdsFormat::Rgba8);
            count += 1;
        }
        if reply.send((name.clone(), result)).is_err() {
            return;
        }
    }
    println!(
        "[Textures] Diffuses ×2 {count}/{n} dont {full} sans recompression, cache {hits}/{n}, {:.2} Mio réservés.",
        total as f64 / MIB as f64
    );
}

impl TextureManager {
    /// Au plus une substitution par image. Seules les captures et mesures
    /// en ligne de commande attendent explicitement la fin du traitement.
    pub(in crate::render) fn poll_upscale(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        groups: &mut [DrawGroup],
        eye: [f32; 3],
        here: u16,
        wait: bool,
    ) {
        if self.upscale.scene.is_none() {
            return;
        }
        self.upscale.begin(self.source.as_ref(), groups, &self.cache, eye, here);
        let deadline = wait.then(|| Instant::now() + Duration::from_secs(60));
        loop {
            let Some(scene) = &mut self.upscale.scene else { return };
            let Some((_, inbox)) = &scene.active else { return };
            let next = if let Some(end) = deadline {
                inbox.recv_timeout(end.saturating_duration_since(Instant::now()))
            } else {
                match inbox.try_recv() {
                    Ok(item) => Ok(item),
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => Err(RecvTimeoutError::Disconnected),
                }
            };
            let Ok((name, result)) = next else {
                if matches!(next, Err(RecvTimeoutError::Timeout)) {
                    eprintln!("[Textures] Attente du ×2 interrompue, résultat partiel.");
                }
                scene.active = None;
                return;
            };
            scene.pending.remove(&name);
            if let Some(Upgrade { image, level, cost }) = result {
                scene.remaining -= cost;
                self.substitute(device, queue, groups, name, image, level);
                if !wait {
                    return;
                }
            }
        }
    }

    fn substitute(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        groups: &mut [DrawGroup],
        name: String,
        image: DdsImage,
        level: Vec<u8>,
    ) {
        let Some(old) = self.get(&name) else { return };
        if groups.iter().any(|g| Arc::ptr_eq(&g.texture, &old) && !usable(g)) {
            return;
        }
        let Some(new) = self.bind(device, queue, &name, &PreparedTexture::Dds(image), Some(&level)) else { return };
        for g in groups {
            if Arc::ptr_eq(&g.texture, &old) {
                g.texture = new.clone();
            }
        }
        self.cache.insert(name, new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::dds::DdsFormat;

    #[test]
    fn full_color_limits_include_the_original_levels() {
        let image = |size: u32| {
            let levels = (0..=size.ilog2()).map(|i| (size >> i, size >> i, vec![])).collect();
            DdsImage::from_levels(DdsFormat::Bc1, levels, false)
        };
        let expected = (0..=10).map(|i| 4 * (1 << (2 * i))).sum::<usize>();
        assert_eq!(full_cost(&image(512), 64 * MIB + expected), Some(expected));
        assert_eq!(full_cost(&image(512), 64 * MIB + expected - 1), None);
        assert_eq!(full_cost(&image(1024), 128 * MIB), None);
        assert_eq!(full_cost(&image(32), 0), None);
    }

    #[test]
    fn a_scene_keeps_only_candidates_and_drops_late_results() {
        let mut loader = Loader::default();
        let levels = [32, 16, 8, 4].map(|n| (n, n, vec![0; (n * n / 2) as usize]));
        let mut image = DdsImage::from_levels(DdsFormat::Bc1, levels.into(), false);
        loader.clear(true);
        assert!(loader.scene.is_none());
        loader.next_mib = Some(16);
        loader.clear(false);
        assert!(loader.scene.is_none());
        loader.clear(true);
        for key in [
            r"menus\a.dds",
            "Fonts/A.dds",
            "ui:mod.dds",
            "visage:1.dds",
            "sol_n.DDS",
            "sol_g.dds",
            "sol.tga",
            "sol.dds",
            "sol.dds|sol_n.dds",
        ] {
            loader.offer(key, &image);
        }
        image.has_alpha = true;
        loader.offer("trou.dds", &image);
        image.has_alpha = false;
        image.format = DdsFormat::Bc5;
        loader.offer("canaux.dds", &image);
        let old = loader.scene.as_mut().unwrap();
        assert_eq!(old.pending.len(), 2);
        // Les deux groupes gardent la même empreinte disque pour la diffuse.
        assert_eq!(old.pending["sol.dds"], old.pending["sol.dds|sol_n.dds"]);
        let (tx, rx) = mpsc::sync_channel(1);
        let token = Arc::new(Batch { source: Weak::new(), names: vec![], limit: 0, remaining: 0 });
        let live = Arc::downgrade(&token);
        old.active = Some((token, rx));
        loader.clear(true);
        assert!(live.upgrade().is_none());
        assert!(tx.send(("sol.dds".to_owned(), None)).is_err());
        assert!(loader.scene.unwrap().pending.is_empty());
    }
}
