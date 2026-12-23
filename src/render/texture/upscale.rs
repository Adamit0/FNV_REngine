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
type Ready = (Vec<String>, Option<Upgrade>);
type Request = (Weak<Batch>, SyncSender<Ready>);

struct Upgrade {
    image: DdsImage,
    level: Vec<u8>,
    cost: usize,
}

struct Batch {
    source: Weak<VirtualFileSystem>,
    names: Vec<(Vec<String>, u64)>,
    limit: u64,
    remaining: usize,
    rgba: usize,
}

/// Une seule image, éventuellement associée à plusieurs cartes de relief.
/// Les liaisons d'origine restent dans le cache des matériaux.
struct Resident<T> {
    bindings: Vec<(Arc<T>, Arc<T>)>,
    cost: usize,
    full: bool,
}

struct Scene {
    limit: u64,
    remaining: usize,
    rgba: usize,
    live: Vec<Resident<wgpu::BindGroup>>,
    dirty: bool,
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

/// Une même matière habille parfois le sol et les bandes qui le raccordent
/// à ses voisins. Leur transparence est peinte sur le terrain. La diffuse,
/// elle, doit être entièrement opaque à tous les niveaux comme pour un mur.
#[derive(Clone, Copy, PartialEq)]
enum Surface {
    Solid,
    Ground,
    Paint,
    Blocked,
}

fn surface(g: &DrawGroup) -> Surface {
    if g.unlit || g.alpha_tested || g.particles.is_some() || g.cast.is_some() || g.visible_from != 0. {
        return Surface::Blocked;
    }
    let flags = match g.instances.as_slice() {
        [i] if i.alpha_threshold == 0. && g.animation.is_empty() && g.mobile.is_empty() => i.flags,
        _ => 0,
    };
    classify(g.layer, g.blend, flags)
}

fn classify(layer: Layer, blend: BlendMode, flags: u32) -> Surface {
    use crate::render::shaders::{MATERIAL_BORDER as BORDER, MATERIAL_GROUND as GROUND};
    match (layer, blend) {
        (Layer::Solid, BlendMode::Opaque) if flags == GROUND => Surface::Ground,
        (Layer::Solid, BlendMode::Opaque) => Surface::Solid,
        (Layer::GroundDecal, BlendMode::Alpha) if flags == GROUND || flags == (GROUND | BORDER) => Surface::Paint,
        _ => Surface::Blocked,
    }
}

#[derive(Default)]
struct Uses {
    solid: bool,
    ground: bool,
    paint: bool,
    blocked: bool,
}

impl Uses {
    fn add(&mut self, surface: Surface) {
        match surface {
            Surface::Solid => self.solid = true,
            Surface::Ground => self.ground = true,
            Surface::Paint => self.paint = true,
            Surface::Blocked => self.blocked = true,
        }
    }

    fn allowed(&self, name: &str) -> bool {
        if self.blocked {
            return false;
        }
        if self.paint {
            // Une peinture seule, ou partagée avec un objet, reste native.
            self.ground && !self.solid && name.split('|').count() <= 2
        } else {
            self.ground || self.solid
        }
    }
}

/// Une grappe peut englober la caméra alors que toutes ses instances
/// sont loin. À distance nulle, privilégier les sphères qui la contiennent
/// réellement, sans dépendre de la direction du regard.
#[derive(Clone, Copy)]
struct Proximity {
    distance: f32,
    inside: bool,
}

impl Proximity {
    const FAR: Self = Self { distance: f32::INFINITY, inside: false };

    fn include(&mut self, gap: f32, eye: [f32; 3], spheres: &[([f32; 3], f32)]) {
        self.distance = self.distance.min(gap.max(0.));
        if gap <= 0. && !self.inside {
            self.inside = spheres.iter().any(|&(p, r)| r > 0. && crate::render::distance2(p, eye) <= r * r);
        }
    }

    fn compare(self, other: Self) -> std::cmp::Ordering {
        self.distance.total_cmp(&other.distance).then_with(|| other.inside.cmp(&self.inside))
    }
}

/// Regrouper après le tri, pour conserver la priorité du matériau le plus
/// proche. Une diffuse est partageable seulement à chemin, contenu et seuil
/// identiques. Les autres cartes restent propres à chaque matériau.
fn aliases(ordered: impl Iterator<Item = (String, u64)>) -> Vec<(Vec<String>, u64)> {
    let mut indices = HashMap::new();
    let mut grouped = Vec::new();
    for (name, id) in ordered {
        let material = super::MaterialKey::parse(&name);
        let path = crate::vfs::bsa::normalize_path(material.diffuse);
        let index = indices.entry((path, id, material.threshold)).or_insert_with(|| {
            let i = grouped.len();
            grouped.push((Vec::new(), id));
            i
        });
        grouped[*index].0.push(name);
    }
    grouped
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
            rgba: BUDGET / 2,
            live: Vec::new(),
            dirty: false,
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
            scene.dirty = true;
        }
    }

    /// Un nouveau lot peut reprendre une texture déjà en cache, sans nouvel envoi.
    pub(in crate::render) fn groups_changed(&mut self, location: u16) {
        if let Some(scene) = &mut self.scene
            && scene.cell.is_some_and(|(here, _, _)| here == location)
        {
            scene.dirty = true;
        }
    }

    pub(in crate::render) fn restore(&self, groups: &mut [DrawGroup]) {
        let Some(scene) = &self.scene else { return };
        if scene.live.is_empty() {
            return;
        }
        let originals: HashMap<_, _> = scene.live.iter().flat_map(|r| &r.bindings)
            .map(|(old, new)| (Arc::as_ptr(new), old)).collect();
        for g in groups {
            if let Some(&old) = originals.get(&Arc::as_ptr(&g.texture)) {
                g.texture = old.clone();
            }
        }
    }

    fn begin(&mut self, source: Option<&Arc<VirtualFileSystem>>, groups: &mut [DrawGroup], cache: &HashMap<String, Arc<wgpu::BindGroup>>, eye: [f32; 3], here: u16) {
        let (Some(scene), Some(source)) = (&self.scene, source) else { return };
        let grid = |v: f32| (v / CELL_SIZE).floor() as i32;
        let cell = (here, grid(eye[0]), grid(eye[1]));
        if scene.cell == Some(cell) && !scene.dirty {
            return;
        }
        // Tout le reclassement se fait entre deux images, sans renvoyer les
        // textures natives à la carte ni modifier les autres lieux montés.
        self.restore(groups);
        let scene = self.scene.as_mut().unwrap();
        if scene.cell.is_some_and(|(place, _, _)| place != here) {
            scene.live.clear();
        }
        scene.dirty = false;
        scene.cell = Some(cell);
        // Couper la réponse précédente. Les noms non servis sont encore
        // en attente et seront classés depuis la nouvelle position.
        scene.active = None;
        if scene.pending.is_empty() {
            return;
        }
        let mut uses = HashMap::new();
        for g in groups.iter().filter(|g| g.location == here) {
            let (usage, near) = uses.entry(Arc::as_ptr(&g.texture)).or_insert_with(|| (Uses::default(), Proximity::FAR));
            let face = surface(g);
            usage.add(face);
            // Seule la base opaque décide de la distance, jamais sa bande.
            if !usage.blocked && face != Surface::Paint {
                for c in &g.clusters {
                    let d = crate::render::distance2(c.center, eye).sqrt() - c.radius;
                    near.include(d, eye, &g.instance_spheres[c.range.clone()]);
                    if near.inside { break; }
                }
            }
        }
        // Une cellule en diagonale suffit pour ne pas rater le coin opposé.
        let mut order = Vec::new();
        for (key, &id) in &scene.pending {
            if let Some(group) = cache.get(key)
                && let Some((usage, d)) = uses.get(&Arc::as_ptr(group))
                && usage.allowed(key) && d.distance <= CELL_SIZE * std::f32::consts::SQRT_2
            {
                order.push((*d, (key.clone(), id)));
            }
        }
        order.sort_by(|a, b| a.0.compare(b.0).then_with(|| a.1.cmp(&b.1)));
        let mut wanted = aliases(order.into_iter().map(|(_, s)| s));
        let sizes: HashMap<_, _> = wanted.iter().flat_map(|(names, _)| {
            names.iter().map(|key| (Arc::as_ptr(&cache[key]), names.len()))
        }).collect();
        // À pied, les textures encore dans le voisinage restent en place.
        (scene.remaining, scene.rgba) = retain_near(&mut scene.live, |ptr| sizes.get(&ptr).copied().unwrap_or(0));
        let kept: HashMap<_, _> = scene.live.iter().flat_map(|r| &r.bindings)
            .map(|(old, new)| (Arc::as_ptr(old), new)).collect();
        if !kept.is_empty() {
            for g in groups {
                if g.location == here && let Some(&new) = kept.get(&Arc::as_ptr(&g.texture)) {
                    g.texture = new.clone();
                }
            }
        }
        wanted.retain(|(names, _)| !kept.contains_key(&Arc::as_ptr(&cache[&names[0]])));
        if wanted.is_empty() || scene.remaining == 0 {
            return;
        }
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
            names: wanted,
            source: Arc::downgrade(source),
            limit: scene.limit,
            remaining: scene.remaining,
            rgba: scene.rgba,
        });
        if self.worker.as_ref().unwrap().send((Arc::downgrade(&batch), reply)).is_ok() {
            scene.active = Some((batch, inbox));
        } else {
            self.worker = None;
        }
    }
}

/// Le budget est débité par image, y compris quand plusieurs matériaux
/// l'utilisent. La dernière liaison éloignée libère la réservation entière.
fn retain_near<T>(live: &mut Vec<Resident<T>>, users: impl Fn(*const T) -> usize) -> (usize, usize) {
    let (mut remaining, mut rgba) = (BUDGET, BUDGET / 2);
    live.retain_mut(|r| {
        r.bindings.retain(|(old, _)| users(Arc::as_ptr(old)) > 0);
        // Si un autre matériau vient d'entrer, préparer tout le lot ensemble
        // pour ne jamais conserver deux versions de la même diffuse.
        let Some((first, _)) = r.bindings.first() else { return false };
        if users(Arc::as_ptr(first)) != r.bindings.len() {
            return false;
        }
        remaining -= r.cost;
        if r.full {
            rgba -= r.cost;
        }
        true
    });
    (remaining, rgba)
}

/// Le groupe natif reste prêt. La carte contient une deuxième chaîne
/// complète, y compris les derniers blocs de 4 × 4.
fn compressed_cost(image: &DdsImage) -> Option<usize> {
    let mut cost = (image.width * image.height * 2) as usize;
    for i in 0..image.mip_count() {
        cost += image.mip(i as usize)?.2.len();
    }
    Some(cost)
}

/// Les images les plus proches arrivent les premières. Le RGBA8 peut prendre
/// au plus la moitié du budget, niveaux distants compris. Le nouveau niveau
/// seul pèse au plus 4 Mio, même devant un mur qui occupe toute la vue.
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
    (cost <= remaining).then_some(cost)
}

fn run(batch: Arc<Batch>, reply: SyncSender<Ready>) {
    let Some(source) = batch.source.upgrade() else { return };
    // Quand la scène abandonne sa référence, le fil de calcul est seul.
    let cancelled = || Arc::strong_count(&batch) == 1;
    let mut remaining = batch.remaining;
    let mut rgba = batch.rgba;
    let mut disk = crate::preferences::directory().and_then(|base| cache::Cache::open(&base, batch.limit).ok());
    if disk.is_none() {
        eprintln!("[Textures] Cache ×2 indisponible, calcul en mémoire seulement.");
    }
    let (mut hits, mut count, mut full, mut total) = (0, 0, 0, 0);
    let n = batch.names.iter().map(|(names, _)| names.len()).sum::<usize>();
    for (names, id) in &batch.names {
        let name = &names[0];
        if cancelled() {
            return;
        }
        let image = source.read_texture(super::material_paths(name).0).ok().and_then(crate::formats::dds::parse);
        let Some(image) = image.filter(|img| candidate(name, img)) else { continue };
        let expected = (image.width * image.height * 2) as usize;
        let Some(cost) = compressed_cost(&image) else { continue };
        if cost > remaining || cache::key(super::material_paths(name).0, &image) != *id {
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
            Some(Upgrade { image, cost, level })
        } else if let Some(cost) = full_cost(&image, remaining.min(rgba)) {
            // Une décision BC1 négative reste valide, même si le budget
            // de cette scène permet un deuxième essai sans recompression.
            let level = load(cache::full_key(*id), expected * 8, filter::direct);
            if level.is_empty() || cancelled() {
                None
            } else {
                filter::expand(&image).map(|image| Upgrade { image, level, cost })
            }
        } else if image.width * image.height <= 512 * 512 {
            // Un autre lieu pourra offrir la place qui manque aujourd'hui.
            hits += usize::from(cached) * names.len();
            continue;
        } else {
            None
        };
        // Compter les matériaux servis, mais ne réserver la diffuse qu’une fois.
        hits += usize::from(cached) * names.len();
        if let Some(upgrade) = &result {
            remaining -= upgrade.cost;
            total += upgrade.cost;
            if upgrade.image.format == DdsFormat::Rgba8 {
                rgba -= upgrade.cost;
                full += names.len();
            }
            count += names.len();
        }
        if reply.send((names.clone(), result)).is_err() {
            return;
        }
    }
    println!(
        "[Textures] Diffuses ×2 {count}/{n} dont {full} sans recompression, cache {hits}/{n}, {:.2} Mio réservés.",
        total as f64 / MIB as f64
    );
}

impl TextureManager {
    /// Au plus une diffuse par image. Seules les captures et mesures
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
            let Ok((names, result)) = next else {
                if matches!(next, Err(RecvTimeoutError::Timeout)) {
                    eprintln!("[Textures] Attente du ×2 interrompue, résultat partiel.");
                }
                scene.active = None;
                return;
            };
            if let Some(Upgrade { image, level, cost }) = result {
                let full = image.format == DdsFormat::Rgba8;
                let bindings = self.substitute(device, queue, groups, here, names, image, level);
                if !bindings.is_empty() {
                    let scene = self.upscale.scene.as_mut().unwrap();
                    scene.remaining -= cost;
                    if full {
                        scene.rgba -= cost;
                    }
                    scene.live.push(Resident { bindings, cost, full });
                }
                if !wait {
                    return;
                }
            } else {
                // Refus définitif du filtre, indépendant de la place libre.
                for name in names {
                    scene.pending.remove(&name);
                }
            }
        }
    }

    fn substitute(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        groups: &mut [DrawGroup],
        here: u16,
        names: Vec<String>,
        image: DdsImage,
        level: Vec<u8>,
    ) -> Vec<(Arc<wgpu::BindGroup>, Arc<wgpu::BindGroup>)> {
        let prepared = PreparedTexture::Dds(image);
        let mut shared = None;
        let mut bindings = Vec::new();
        for name in names {
            let Some(old) = self.get(&name) else { continue };
            let mut uses = Uses::default();
            for g in groups.iter().filter(|g| g.location == here && Arc::ptr_eq(&g.texture, &old)) {
                uses.add(surface(g));
            }
            if !uses.allowed(&name) {
                continue;
            }
            if shared.is_none() {
                let path = super::material_paths(&name).0;
                shared = self.upload_levels(device, queue, path, &prepared, Some(&level), true);
                if shared.is_none() {
                    break;
                }
            }
            let Some(new) = self.bind(device, queue, &name, &prepared, shared.as_ref()) else { continue };
            for g in &mut *groups {
                if g.location == here && Arc::ptr_eq(&g.texture, &old) {
                    g.texture = new.clone();
                }
            }
            bindings.push((old, new));
        }
        bindings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::dds::DdsFormat;

    #[test]
    fn ground_and_its_strips_change_together_or_not_at_all() {
        use Surface::*;
        let eligible = |faces: &[Surface], name: &str| {
            let mut usage = Uses::default();
            for &face in faces {
                usage.add(face);
            }
            usage.allowed(name)
        };
        let key = "sol.dds|sol_n.dds";
        assert!(eligible(&[Ground, Paint, Paint], key));
        assert!(eligible(&[Paint, Ground], "sol.dds"));
        assert!(eligible(&[Solid, Ground], "mur.dds|||"));
        assert!(!eligible(&[], key));
        assert!(!eligible(&[Paint], key));
        assert!(!eligible(&[Paint, Solid], key));
        assert!(!eligible(&[Ground, Paint, Solid], key));
        assert!(!eligible(&[Blocked, Ground, Paint], key));
        assert!(!eligible(&[Ground, Paint], "sol.dds|sol_n.dds|||128"));
    }

    #[test]
    fn only_the_two_static_ground_paints_can_accompany_a_solid_base() {
        use crate::render::shaders::{MATERIAL_BORDER as BORDER, MATERIAL_GROUND as GROUND};
        use Layer::GroundDecal;
        use BlendMode::Alpha;
        for flags in [GROUND, GROUND | BORDER] {
            assert!(classify(GroundDecal, Alpha, flags) == Surface::Paint);
            assert!(classify(GroundDecal, BlendMode::Additive, flags) == Surface::Blocked);
            assert!(classify(Layer::Cutout, Alpha, flags) == Surface::Blocked);
        }
        for flags in [0, BORDER, GROUND | 0x80] {
            assert!(classify(GroundDecal, Alpha, flags) == Surface::Blocked);
        }
    }

    #[test]
    fn only_actual_instances_break_a_tie_at_zero_distance() {
        let eye = [0.; 3];
        let gap = [([-10., 0., 0.], 1.), ([10., 0., 0.], 1.), (eye, 0.)];
        let mut empty = Proximity::FAR;
        empty.include(-11., eye, &gap);
        let mut close = empty;
        close.include(-3., eye, &[([2., 0., 0.], 2.)]);
        close.include(-11., eye, &gap);
        assert!(close.compare(empty).is_lt());
        assert!(empty.compare(close).is_gt());
        let mut other = Proximity::FAR;
        other.include(-5., eye, &[(eye, 5.)]);
        assert!(other.compare(close).is_eq());
        let mut further = Proximity::FAR;
        further.include(0.25, eye, &[([1.25, 0., 0.], 1.)]);
        assert!(empty.compare(further).is_lt());
    }

    #[test]
    fn aliases_keep_the_nearest_rank_and_each_material_key() {
        let names = [
            ("a/bois.dds|grain.dds", 1),
            ("mur.dds", 2),
            (r"A\Bois.DDS|metal.dds|c.dds|m.dds|0|e.dds", 1),
            ("a/bois.dds|n.dds|||128", 1),
            ("a/bois.dds|b.dds", 2),
        ];
        let result = aliases(names.into_iter().map(|(k, id)| (k.to_string(), id)));
        assert_eq!(result.len(), 4);
        assert_eq!(result[0].0, [names[0].0, names[2].0]);
        assert_eq!(result[1].0, [names[1].0]);
        assert_eq!(result[2].0, [names[3].0]);
        assert_eq!(result[3].0, [names[4].0]);
    }

    #[test]
    fn compressed_budget_counts_all_levels_even_smaller_than_a_block() {
        let levels = [32u32, 16, 8, 4, 2, 1].map(|n| (n, n, vec![0; (n.div_ceil(4).pow(2) * 8) as usize]));
        let image = DdsImage::from_levels(DdsFormat::Bc1, levels.into(), false);
        assert_eq!(compressed_cost(&image), Some(2048 + 512 + 128 + 32 + 8 + 8 + 8));
    }

    #[test]
    fn leaving_the_last_user_releases_a_shared_image_once() {
        let pair = || (Arc::new(1), Arc::new(2));
        let mut live = vec![
            Resident { bindings: vec![pair(), pair()], cost: 5 * MIB, full: true },
            Resident { bindings: vec![pair()], cost: 2 * MIB, full: false },
        ];
        let remaining = (121 * MIB, 59 * MIB);
        let single = Arc::as_ptr(&live[1].bindings[0].0);
        assert_eq!(retain_near(&mut live, |p| if p == single { 1 } else { 2 }), remaining);
        let first = Arc::as_ptr(&live[0].bindings[0].0);
        assert_eq!(retain_near(&mut live, |p| usize::from(p != first)), remaining);
        assert_eq!(live[0].bindings.len(), 1);
        let last = Arc::as_ptr(&live[0].bindings[0].0);
        let view = Arc::downgrade(&live[0].bindings[0].1);
        assert_eq!(retain_near(&mut live, |p| usize::from(p != last)), (126 * MIB, 64 * MIB));
        assert!(view.upgrade().is_none());
        // Un second matériau approche. Repartir de la vue native avant
        // de substituer les deux liaisons au prix d'une seule chaîne.
        assert_eq!(retain_near(&mut live, |_| 2), (BUDGET, BUDGET / 2));
        assert!(live.is_empty());
    }

    #[test]
    fn full_color_limits_include_the_original_levels() {
        let image = |size: u32| {
            let levels = (0..=size.ilog2()).map(|i| (size >> i, size >> i, vec![])).collect();
            DdsImage::from_levels(DdsFormat::Bc1, levels, false)
        };
        let expected = (0..=10).map(|i| 4 * (1 << (2 * i))).sum::<usize>();
        assert_eq!(full_cost(&image(512), expected), Some(expected));
        assert_eq!(full_cost(&image(512), expected - 1), None);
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
        old.cell = Some((1, 0, 0));
        old.dirty = false;
        loader.groups_changed(2);
        assert!(!loader.scene.as_ref().unwrap().dirty);
        loader.groups_changed(1);
        let old = loader.scene.as_mut().unwrap();
        assert!(old.dirty);
        assert_eq!(old.pending.len(), 2);
        // Les deux groupes gardent la même empreinte disque pour la diffuse.
        assert_eq!(old.pending["sol.dds"], old.pending["sol.dds|sol_n.dds"]);
        let (tx, rx) = mpsc::sync_channel(1);
        let token = Arc::new(Batch { source: Weak::new(), names: vec![], limit: 0, remaining: 0, rgba: 0 });
        let live = Arc::downgrade(&token);
        old.active = Some((token, rx));
        loader.clear(true);
        assert!(live.upgrade().is_none());
        assert!(tx.send((vec!["sol.dds".to_owned()], None)).is_err());
        assert!(loader.scene.unwrap().pending.is_empty());
    }
}
