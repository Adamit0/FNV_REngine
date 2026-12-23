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
const LARGE_BUDGET: usize = 64 * MIB;
const SMALL_AREA: u32 = 512 * 512;
type DirectCost = (Pool, usize);

enum Ready {
    Install(Vec<String>, Upgrade),
    Costs(Vec<(u64, DirectCost)>),
    Refused(Vec<String>),
}
type Request = (Weak<Batch>, SyncSender<Ready>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pool {
    Bc1,
    Rgba,
    Large,
}

/// Le supplément ne prend aucune place aux textures déjà admises. Un solde
/// nul peut se reconstituer au changement de lieu, l'option éteinte reste absente.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Budget {
    remaining: usize,
    rgba: usize,
    large: Option<usize>,
}

impl Budget {
    fn new(large: bool) -> Self {
        Self { remaining: BUDGET, rgba: BUDGET / 2, large: large.then_some(LARGE_BUDGET) }
    }

    fn direct(self, image: &DdsImage) -> (Pool, Option<usize>) {
        if image.width * image.height > SMALL_AREA {
            (Pool::Large, self.large)
        } else {
            (Pool::Rgba, Some(self.remaining.min(self.rgba)))
        }
    }

    /// Une diffuse dont le BC1 a échoué n'a plus qu'une possibilité.
    /// Vérifier sa place avant de rouvrir l'archive.
    fn allows(self, direct: Option<DirectCost>) -> bool {
        match direct {
            Some((Pool::Large, cost)) => self.large.is_some_and(|free| free >= cost),
            Some((Pool::Rgba, cost)) => self.remaining.min(self.rgba) >= cost,
            _ => true,
        }
    }

    fn reserve(&mut self, pool: Pool, cost: usize) {
        match pool {
            Pool::Bc1 => self.remaining -= cost,
            Pool::Rgba => {
                self.remaining -= cost;
                self.rgba -= cost;
            }
            Pool::Large => *self.large.as_mut().expect("grandes textures activées") -= cost,
        }
    }
}

struct Upgrade {
    image: DdsImage,
    level: Vec<u8>,
    cost: usize,
    pool: Pool,
}

struct Batch {
    source: Weak<VirtualFileSystem>,
    names: Vec<(Vec<String>, u64, Option<DirectCost>)>,
    exchange: Option<usize>,
    limit: u64,
    budget: Budget,
}

/// Une seule image, éventuellement associée à plusieurs cartes de relief.
/// Les liaisons d'origine restent dans le cache des matériaux.
struct Resident<T> {
    bindings: Vec<(Arc<T>, Arc<T>)>,
    promoted: bool,
    cost: usize,
    pool: Pool,
}

struct Scene {
    limit: u64,
    budget: Budget,
    live: Vec<Resident<wgpu::BindGroup>>,
    dirty: bool,
    pending: HashMap<String, u64>,
    // Après refus du BC1, garder le coût RGBA par empreinte du DDS.
    // Les autres matières de la même diffuse en profitent aussi.
    direct_only: HashMap<u64, DirectCost>,
    cell: Option<(u16, i32, i32)>,
    active: Option<(Arc<Batch>, Receiver<Ready>)>,
}

#[derive(Default)]
pub(in crate::render) struct Loader {
    /// Cache sur disque en Mio, puis autorisation des grandes diffuses.
    pub(in crate::render) next: Option<(u32, bool)>,
    /// Ce que `scene` applique, pour voir que le choix a changé depuis.
    current: Option<(u32, bool)>,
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
        self.current != self.next
    }

    pub(super) fn clear(&mut self, supported: bool) {
        self.current = self.next;
        self.scene = self.next.filter(|_| supported).map(|(mib, large)| Scene {
            limit: u64::from(mib) * MIB as u64,
            budget: Budget::new(large),
            live: Vec::new(),
            dirty: false,
            pending: HashMap::new(),
            direct_only: HashMap::new(),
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
            // Une pièce lue d’avance envoie ses textures avant ses lots.
            // Pour un nouveau nom, add_group signalera le lieu concerné.
            let id = cache::key(super::material_paths(key).0, image);
            if scene.pending.insert(key.to_owned(), id).is_some() {
                scene.dirty = true;
            }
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

    /// Les trois réglages partagent les mêmes liaisons natives. En changeant
    /// de plafond, couper la réponse en vol et reclasser les seuls ajouts.
    pub(in crate::render) fn adjust(&mut self, groups: &mut [DrawGroup]) {
        if self.current.is_none() || !self.stale() {
            return;
        }
        let Some((mib, large)) = self.next else {
            self.restore(groups);
            self.clear(false);
            return;
        };
        if !large {
            self.restore_if(groups, |p| p == Pool::Large);
        }
        let Some(scene) = &mut self.scene else { return };
        self.current = self.next;
        // En retirant le supplément, les autres réservations ne bougent pas.
        // Relancer seulement si la liste a changé ou si le lot était incomplet.
        scene.dirty |= large || scene.active.is_some();
        scene.active = None;
        scene.limit = u64::from(mib) * MIB as u64;
        scene.budget.large = large.then_some(LARGE_BUDGET);
        if !large {
            scene.live.retain(|r| r.pool != Pool::Large);
        }
    }

    pub(in crate::render) fn restore(&self, groups: &mut [DrawGroup]) {
        self.restore_if(groups, |_| true);
    }

    fn restore_if(&self, groups: &mut [DrawGroup], selected: impl Fn(Pool) -> bool) {
        let Some(scene) = &self.scene else { return };
        let originals: HashMap<_, _> = scene.live.iter().filter(|r| selected(r.pool)).flat_map(|r| &r.bindings)
            .map(|(old, new)| (Arc::as_ptr(new), old)).collect();
        if originals.is_empty() {
            return;
        }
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
        let crossed = !scene.dirty && scene.active.is_none()
            && scene.cell.is_some_and(|previous| previous.0 == here && previous != cell);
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
        let inside = order.first().is_some_and(|(near, _)| near.inside);
        let wanted = aliases(order.into_iter().map(|(_, s)| s));
        let sizes: HashMap<_, _> = wanted.iter().enumerate().flat_map(|(rank, (names, _))| {
            names.iter().map(move |key| (Arc::as_ptr(&cache[key]), (names.len(), rank)))
        }).collect();
        // À pied, les textures encore dans le voisinage restent en place.
        scene.budget = retain_near(&mut scene.live, scene.budget.large.is_some(), |ptr| sizes.get(&ptr).map_or(0, |v| v.0));
        let kept: HashMap<_, _> = scene.live.iter().flat_map(|r| &r.bindings)
            .map(|(old, new)| (Arc::as_ptr(old), new)).collect();
        if !kept.is_empty() {
            for g in groups {
                if g.location == here && let Some(&new) = kept.get(&Arc::as_ptr(&g.texture)) {
                    g.texture = new.clone();
                }
            }
        }
        let mut first = None;
        let mut wanted: Vec<_> = wanted.into_iter().enumerate().filter_map(|(rank, (names, id))| {
            if kept.contains_key(&Arc::as_ptr(&cache[&names[0]])) {
                return None;
            }
            let direct = scene.direct_only.get(&id).copied();
            if scene.budget.allows(direct) {
                return Some((names, id, direct));
            }
            if rank == 0 && crossed && inside && names.len() == 1 {
                first = Some((names, id, direct));
            }
            None
        }).collect();
        let mut budget = scene.budget;
        let mut exchange = None;
        if wanted.is_empty() {
            // Essai isolé, sans prendre la place d’un chargement ordinaire.
            // La réservation réelle ne bouge pas tant que le résultat manque.
            let Some((names, id, Some(price))) = first else { return };
            let Some(slot) = donor(&scene.live, price, |p| {
                (!uses[&p].1.inside).then_some(sizes[&p].1)
            }) else { return };
            exchange = Some(slot);
            budget = Budget { remaining: price.1, rgba: price.1, large: (price.0 == Pool::Large).then_some(price.1) };
            wanted.push((names, id, Some(price)));
        } else if budget.remaining == 0 && budget.large.unwrap_or(0) == 0 {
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
            exchange,
            source: Arc::downgrade(source),
            limit: scene.limit,
            budget,
        });
        if self.worker.as_ref().unwrap().send((Arc::downgrade(&batch), reply)).is_ok() {
            scene.active = Some((batch, inbox));
        } else {
            self.worker = None;
        }
    }
}

/// Une seule promotion par réserve, jusqu’au départ naturel de l’image.
/// Garder les textures partagées et celles qui entourent encore la caméra.
fn donor<T>(live: &[Resident<T>], price: DirectCost, rank: impl Fn(*const T) -> Option<usize>) -> Option<usize> {
    if price.0 == Pool::Bc1 || live.iter().any(|r| r.pool == price.0 && r.promoted) {
        return None;
    }
    live.iter().enumerate().filter_map(|(i, r)| {
        let [(old, _)] = r.bindings.as_slice() else { return None };
        if (r.pool, r.cost) != price { return None; }
        Some((rank(Arc::as_ptr(old))?, i))
    }).max().map(|(_, i)| i)
}

/// Toutes les sorties ordinaires de upload_levels sont contrôlées avant
/// de rendre la place. Une vue partagée suffit ensuite à bind.
fn complete(image: &DdsImage, level: &[u8], max: u32) -> bool {
    let side = image.width.max(image.height);
    image.format == DdsFormat::Rgba8 && !image.is_cube()
        && image.width.min(image.height) > 0 && side <= 1024.min(max / 2)
        && (1..=side.ilog2() + 1).contains(&image.mip_count())
        && level.len() == (image.width * image.height * 16) as usize
        && (0..image.mip_count()).all(|i| image.face_mip(0, i as usize).is_some_and(|(w, h, bytes)| {
            w == (image.width >> i).max(1) && h == (image.height >> i).max(1)
                && bytes.len() == (w * h * 4) as usize
        }))
}

/// Le budget est débité par image, y compris quand plusieurs matériaux
/// l'utilisent. La dernière liaison éloignée libère la réservation entière.
fn retain_near<T>(live: &mut Vec<Resident<T>>, large: bool, users: impl Fn(*const T) -> usize) -> Budget {
    let mut budget = Budget::new(large);
    live.retain_mut(|r| {
        r.bindings.retain(|(old, _)| users(Arc::as_ptr(old)) > 0);
        // Si un autre matériau vient d'entrer, préparer tout le lot ensemble
        // pour ne jamais conserver deux versions de la même diffuse.
        let Some((first, _)) = r.bindings.first() else { return false };
        if users(Arc::as_ptr(first)) != r.bindings.len() {
            return false;
        }
        budget.reserve(r.pool, r.cost);
        true
    });
    budget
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

/// Compter toute la chaîne RGBA8, jusqu'à 16 Mio pour le seul niveau ajouté.
/// Le filtre limite chaque côté de la texture source à 1024 texels.
fn full_cost(image: &DdsImage, remaining: usize) -> Option<usize> {
    if ![image.width, image.height].into_iter().all(|v| (1..=1024).contains(&v)) {
        return None;
    }
    let mut cost = (image.width * image.height * 16) as usize;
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
    let mut budget = batch.budget;
    let mut disk = crate::preferences::directory().and_then(|base| cache::Cache::open(&base, batch.limit).ok());
    if disk.is_none() {
        eprintln!("[Textures] Cache ×2 indisponible, calcul en mémoire seulement.");
    }
    let (mut hits, mut count, mut full, mut total) = (0, 0, 0, 0);
    // Un seul envoi pour tous les coûts. Aucun aller-retour par refus
    // de quota sur le canal qui alimente le fil de rendu.
    let mut costs = Vec::new();
    let mut n = 0;
    for (names, id, known) in &batch.names {
        let name = &names[0];
        if cancelled() {
            return;
        }
        // Une diffuse précédente peut avoir pris la place entre-temps.
        if !budget.allows(*known) {
            continue;
        }
        n += names.len();
        let image = source.read_texture(super::material_paths(name).0).ok().and_then(crate::formats::dds::parse);
        let Some(image) = image.filter(|img| candidate(name, img)) else { continue };
        let expected = (image.width * image.height * 2) as usize;
        let Some(cost) = compressed_cost(&image) else { continue };
        let (pool, room) = budget.direct(&image);
        let direct = room.and_then(|bytes| full_cost(&image, bytes));
        if (cost > budget.remaining && direct.is_none()) || cache::key(super::material_paths(name).0, &image) != *id {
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
            {
                c.remember(key, &bytes);
            }
            bytes
        };
        let level = if known.is_some() { Vec::new() } else { load(*id, expected, filter::generate) };
        if cancelled() {
            return;
        }
        let result = if !level.is_empty() {
            // Seul un refus visuel du BC1 autorise le second essai.
            if cost > budget.remaining {
                continue;
            }
            Some(Upgrade { image, cost, level, pool: Pool::Bc1 })
        } else if let Some(cost) = direct {
            // Une décision BC1 négative reste valide, même si le budget
            // de cette scène permet un deuxième essai sans recompression.
            let mut level = load(cache::full_key(*id), expected * 8, filter::direct);
            // Limiter cet essai supplémentaire aux petites surfaces. Pour
            // les grandes, le filtre direct reste le dernier choix.
            if pool == Pool::Rgba && level.is_empty() && !cancelled() {
                level = load(cache::detail_key(*id), expected * 8, filter::detail);
            }
            if level.is_empty() || cancelled() {
                None
            } else {
                filter::expand(&image).map(|image| Upgrade { image, level, cost, pool })
            }
        } else {
            // Un autre lieu ou un autre réglage pourra offrir cette place.
            hits += usize::from(cached) * names.len();
            if let Some(cost) = full_cost(&image, usize::MAX) {
                costs.push((*id, (pool, cost)));
            }
            continue;
        };
        // Compter les matériaux servis, mais ne réserver la diffuse qu’une fois.
        hits += usize::from(cached) * names.len();
        if let Some(upgrade) = &result {
            budget.reserve(upgrade.pool, upgrade.cost);
            total += upgrade.cost;
            if upgrade.pool != Pool::Bc1 {
                if known.is_none() {
                    costs.push((*id, (upgrade.pool, upgrade.cost)));
                }
                full += names.len();
            }
            count += names.len();
        }
        let ready = match result {
            Some(upgrade) => Ready::Install(names.clone(), upgrade),
            None => Ready::Refused(names.clone()),
        };
        if reply.send(ready).is_err() {
            return;
        }
    }
    if !costs.is_empty() && reply.send(Ready::Costs(costs)).is_err() {
        return;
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
            let Some((batch, inbox)) = &scene.active else { return };
            let exchange = batch.exchange;
            let next = if let Some(end) = deadline {
                inbox.recv_timeout(end.saturating_duration_since(Instant::now()))
            } else {
                match inbox.try_recv() {
                    Ok(item) => Ok(item),
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => Err(RecvTimeoutError::Disconnected),
                }
            };
            let Ok(result) = next else {
                if matches!(next, Err(RecvTimeoutError::Timeout)) {
                    eprintln!("[Textures] Attente du ×2 interrompue, résultat partiel.");
                }
                scene.active = None;
                return;
            };
            match result {
                Ready::Costs(costs) => scene.direct_only.extend(costs),
                Ready::Refused(names) => {
                    for name in names {
                        scene.pending.remove(&name);
                    }
                }
                Ready::Install(names, upgrade) => {
                    let (pool, cost) = (upgrade.pool, upgrade.cost);
                    let bindings = self.substitute(device, queue, groups, here, names, upgrade, exchange);
                    if !bindings.is_empty() {
                        let scene = self.upscale.scene.as_mut().unwrap();
                        if exchange.is_none() {
                            scene.budget.reserve(pool, cost);
                        }
                        scene.live.push(Resident { bindings, cost, pool, promoted: exchange.is_some() });
                    }
                    if !wait {
                        return;
                    }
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
        upgrade: Upgrade,
        exchange: Option<usize>,
    ) -> Vec<(Arc<wgpu::BindGroup>, Arc<wgpu::BindGroup>)> {
        let Upgrade { image, level, cost, pool } = upgrade;
        if exchange.is_some() && (names.len() != 1 || !complete(&image, &level, device.limits().max_texture_dimension_2d)) {
            return Vec::new();
        }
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
                if let Some(i) = exchange {
                    // L’image est prête et sa seule liaison est toujours admissible.
                    // Libérer l’ancienne avant la création, sans réécrire une vue en vol.
                    let scene = self.upscale.scene.as_mut().unwrap();
                    let Some(r) = scene.live.get(i) else { break };
                    let [(native, current)] = r.bindings.as_slice() else { break };
                    let users = groups.iter().filter(|g| g.location == here && Arc::ptr_eq(&g.texture, current)).count();
                    if (r.pool, r.cost) != (pool, cost) || users == 0 || Arc::strong_count(current) != users + 1 {
                        break;
                    }
                    for g in &mut *groups {
                        if g.location == here && Arc::ptr_eq(&g.texture, current) {
                            g.texture = native.clone();
                        }
                    }
                    scene.live.swap_remove(i);
                }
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
    fn only_one_promotion_reuses_an_equal_reservation() {
        let pair = |i| (Arc::new(i), Arc::new(i));
        let mut live = vec![
            Resident { bindings: vec![pair(1)], cost: MIB, pool: Pool::Rgba, promoted: false },
            Resident { bindings: vec![pair(2)], cost: MIB, pool: Pool::Rgba, promoted: false },
        ];
        let price = (Pool::Rgba, MIB);
        let first = Arc::as_ptr(&live[0].bindings[0].0);
        let rank = |p| Some(if p == first { 9 } else { 4 });
        assert_eq!(donor(&live, price, rank), Some(0));
        assert_eq!(donor(&live, price, |p| (p != first).then_some(4)), Some(1));
        assert_eq!(donor(&live, price, |_| None), None);
        assert_eq!(donor(&live, (Pool::Rgba, 2 * MIB), rank), None);
        assert_eq!(donor(&live, (Pool::Large, MIB), rank), None);
        live[0].bindings.push(pair(3));
        assert_eq!(donor(&live, price, rank), Some(1));
        live[1].promoted = true;
        live[0].bindings.pop();
        assert_eq!(donor(&live, price, rank), None);
    }

    #[test]
    fn a_short_level_cannot_displace_a_resident() {
        let image = |n| DdsImage::from_levels(DdsFormat::Rgba8, vec![(4, 4, vec![0; 64]), (2, 2, vec![0; n])], false);
        assert!(complete(&image(16), &[0; 256], 8));
        assert!(!complete(&image(16), &[0; 256], 4));
        assert!(!complete(&image(16), &[0; 255], 8));
        assert!(!complete(&image(15), &[0; 256], 8));
    }

    #[test]
    fn leaving_the_last_user_releases_a_shared_image_once() {
        let pair = || (Arc::new(1), Arc::new(2));
        let mut live = vec![
            Resident { promoted: false, bindings: vec![pair(), pair()], cost: 5 * MIB, pool: Pool::Rgba },
            Resident { promoted: false, bindings: vec![pair()], cost: 2 * MIB, pool: Pool::Bc1 },
        ];
        let remaining = Budget { remaining: 121 * MIB, rgba: 59 * MIB, large: None };
        let single = Arc::as_ptr(&live[1].bindings[0].0);
        assert_eq!(retain_near(&mut live, false, |p| if p == single { 1 } else { 2 }), remaining);
        let first = Arc::as_ptr(&live[0].bindings[0].0);
        assert_eq!(retain_near(&mut live, false, |p| usize::from(p != first)), remaining);
        assert_eq!(live[0].bindings.len(), 1);
        let last = Arc::as_ptr(&live[0].bindings[0].0);
        let view = Arc::downgrade(&live[0].bindings[0].1);
        assert_eq!(retain_near(&mut live, false, |p| usize::from(p != last)), Budget { remaining: 126 * MIB, ..Budget::new(false) });
        assert!(view.upgrade().is_none());
        // Un second matériau approche. Repartir de la vue native avant
        // de substituer les deux liaisons au prix d'une seule chaîne.
        assert_eq!(retain_near(&mut live, false, |_| 2), Budget::new(false));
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
        assert_eq!(full_cost(&image(2048), 128 * MIB), None);
        assert_eq!(full_cost(&image(32), 0), None);
    }

    #[test]
    fn large_rgba_never_displaces_small_or_compressed_images() {
        let levels = (0..=10).map(|i| (1024 >> i, 1024 >> i, vec![])).collect();
        let image = DdsImage::from_levels(DdsFormat::Bc1, levels, false);
        let rectangle = |h| DdsImage::from_levels(DdsFormat::Bc1, vec![(1024, h, vec![])], false);
        let base = Budget::new(false);
        assert_eq!(base.direct(&image), (Pool::Large, None));
        assert_eq!(base.direct(&rectangle(256)), (Pool::Rgba, Some(64 * MIB)));
        let mut budget = Budget::new(true);
        assert_eq!(budget.direct(&rectangle(512)), (Pool::Large, Some(LARGE_BUDGET)));
        let bytes = 22_369_620; // 2048² jusqu'à 1²
        for _ in 0..3 {
            let (pool, room) = budget.direct(&image);
            assert_eq!(full_cost(&image, room.unwrap()), Some(bytes));
            budget.reserve(pool, bytes);
        }
        assert_eq!(budget.direct(&image), (Pool::Large, Some(4)));
        assert_eq!(full_cost(&image, 4), None);
        assert_eq!(budget.remaining, base.remaining);
        assert_eq!(budget.rgba, base.rgba);
        budget.reserve(Pool::Rgba, 64 * MIB);
        budget.reserve(Pool::Bc1, 64 * MIB);
        assert_eq!(budget, Budget { remaining: 0, rgba: 0, large: Some(4) });
    }

    #[test]
    fn a_shared_large_image_returns_its_own_reservation() {
        let pair = || (Arc::new(1), Arc::new(2));
        let mut live = vec![Resident { promoted: false, bindings: vec![pair(), pair()], cost: 20 * MIB, pool: Pool::Large }];
        let used = Budget { large: Some(44 * MIB), ..Budget::new(true) };
        assert_eq!(retain_near(&mut live, true, |_| 2), used);
        let first = Arc::as_ptr(&live[0].bindings[0].0);
        assert_eq!(retain_near(&mut live, true, |p| usize::from(p != first)), used);
        assert_eq!(retain_near(&mut live, true, |_| 0), Budget::new(true));
    }

    #[test]
    fn a_known_cost_waits_for_its_own_room_after_bc1_failed() {
        let mut b = Budget::new(true);
        let large = Some((Pool::Large, 22_369_620));
        let small = Some((Pool::Rgba, MIB));
        assert!(!Budget::new(false).allows(large));
        for _ in 0..3 {
            assert!(b.allows(large));
            b.reserve(Pool::Large, 22_369_620);
        }
        assert!(!b.allows(large));
        assert!(b.allows(small));
        b.reserve(Pool::Rgba, 64 * MIB);
        assert!(!b.allows(small));
        assert!(b.allows(None));
        assert!(Budget::new(true).allows(large));
    }

    #[test]
    fn leaving_large_only_restarts_work_when_the_current_batch_is_unfinished() {
        for (dirty, active) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut loader = Loader { next: Some((16, true)), ..Loader::default() };
            loader.clear(true);
            let scene = loader.scene.as_mut().unwrap();
            scene.dirty = dirty;
            let late = active.then(|| {
                let (tx, rx) = mpsc::sync_channel(1);
                let token = Arc::new(Batch { source: Weak::new(), names: vec![], exchange: None, limit: 0, budget: scene.budget });
                scene.active = Some((token, rx));
                tx
            });
            scene.budget.reserve(Pool::Rgba, MIB);
            scene.budget.reserve(Pool::Large, 3 * MIB);
            loader.next = Some((16, false));
            loader.adjust(&mut []);
            let scene = loader.scene.as_ref().unwrap();
            assert_eq!(scene.dirty, dirty || active);
            assert!(!loader.stale() && scene.active.is_none());
            if let Some(tx) = late {
                assert!(matches!(tx.try_send(Ready::Costs(vec![])), Err(mpsc::TrySendError::Disconnected(_))));
            }
            let mut expected = Budget::new(false);
            expected.reserve(Pool::Rgba, MIB);
            assert_eq!(scene.budget, expected);
        }
    }

    #[test]
    fn preparing_another_room_leaves_the_current_batch_alone() {
        let levels = [32, 16, 8, 4].map(|n| (n, n, vec![0; (n * n / 2) as usize]));
        let image = DdsImage::from_levels(DdsFormat::Bc1, levels.into(), false);
        let mut loader = Loader::default();
        loader.next = Some((16, false));
        loader.clear(true);
        loader.scene.as_mut().unwrap().cell = Some((1, 0, 0));

        loader.offer("mur.dds", &image);
        loader.groups_changed(2);
        assert!(!loader.scene.as_ref().unwrap().dirty);
        // Le même matériau arrive ici sans nouvel envoi de la texture.
        loader.groups_changed(1);
        assert!(loader.scene.as_ref().unwrap().dirty);
    }

    #[test]
    fn a_scene_keeps_only_candidates_and_drops_late_results() {
        let mut loader = Loader::default();
        let levels = [32, 16, 8, 4].map(|n| (n, n, vec![0; (n * n / 2) as usize]));
        let mut image = DdsImage::from_levels(DdsFormat::Bc1, levels.into(), false);
        loader.clear(true);
        assert!(loader.scene.is_none());
        loader.next = Some((16, false));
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
        let token = Arc::new(Batch { source: Weak::new(), names: vec![], exchange: None, limit: 0, budget: old.budget });
        let live = Arc::downgrade(&token);
        old.active = Some((token, rx));
        assert!(!loader.stale());
        loader.next = Some((16, true));
        assert!(loader.stale());
        let scene = loader.scene.as_mut().unwrap();
        scene.pending.insert("mur.dds".into(), 42);
        scene.direct_only.insert(42, (Pool::Large, MIB));
        scene.dirty = false;
        loader.adjust(&mut []);
        let scene = loader.scene.as_ref().unwrap();
        assert!(!loader.stale() && scene.dirty);
        assert_eq!(scene.direct_only.get(&42), Some(&(Pool::Large, MIB)));
        assert_eq!(scene.pending.len(), 3);
        assert_eq!(scene.pending["mur.dds"], 42);
        assert_eq!(loader.scene.as_ref().unwrap().budget, Budget::new(true));
        assert!(live.upgrade().is_none());
        assert!(tx.send(Ready::Refused(vec!["sol.dds".to_owned()])).is_err());
        loader.next = None;
        loader.adjust(&mut []);
        assert!(loader.scene.is_none());
        assert!(!loader.stale());
    }
}
