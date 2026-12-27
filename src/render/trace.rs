//! Lancer de rayons matériel : la scène mise en arbres pour la carte graphique.
//!
//! # Ce que les rayons remplacent
//!
//! Le reste du moteur devine ce qu'un pixel ne voit pas de lui-même : une carte d'ombre a ses texels,
//! un reflet s'arrête au bord de l'écran, une sonde se trompe d'un mètre. Ici le pixel pose la question
//! à la géométrie. Trois niveaux, chacun ajoutant au précédent :
//!
//! 1. les **ombres** du soleil, de la lune et des lampes ;
//! 2. les **reflets** de l'eau, des vitres et des matières polies ;
//! 3. la **lumière indirecte**, un rayon par pixel, dans une passe à part ([`super::gather`]).
//!
//! Sans la carte qu'il faut, ou l'option éteinte, rien de ce module n'existe : ni pipeline, ni
//! tampon, et l'image est au bit près celle d'avant.
//!
//! # Deux mondes
//!
//! Un arbre se refait en entier dès qu'une pièce y bouge. Le décor fixe a donc le sien, refait quand
//! l'œil s'est éloigné de [`STEP`] ; les objets que la physique tient, les portes et les corps vivent
//! dans un second, petit, refait à chaque image. Un rayon interroge les deux.
//!
//! # Ce qui reste aux cartes d'ombre
//!
//! L'herbe et les feuillages ploient dans le shader : leur arbre est figé au repos, et des dizaines de
//! milliers de touffes n'y tiendraient pas. Leur ombre vient toujours des cascades, dans trois tranches
//! à elles seules ; le pixel retient la plus sombre des deux réponses. L'air éclairé et les fumées, qui
//! n'ont que faire d'un bord net, lisent toujours les cascades complètes.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};

use super::shaders::{self, ModelVertex};
use super::{BlendMode, DrawGroup, Layer, PIPELINE_COUNT, Renderer, distance2, make_model_pipeline};

/// Le plus haut niveau.
pub const MOST: u8 = 3;

/// Déplacement de l'œil qui demande de revoir le décor fixe. Les niveaux de détail se relaient
/// d'après la distance : au-delà, l'arbre ne serait plus fait des modèles qu'on voit.
const STEP: f32 = 400.0;
/// Une pièce plus petite que cette part de sa distance n'entre pas dans l'arbre : à 60 degrés de
/// champ, c'est deux pixels et demi en 1440p.
const SMALL: f32 = 0.0015;
/// En deçà, tout y entre.
const CLOSE: f32 = 3000.0;
/// Triangles confiés à la carte par image quand le joueur avance. Le reste attend l'image suivante,
/// sous les ombres des cascades.
const BUDGET: u32 = 400_000;
/// Triangles d'un même envoi : la mémoire de travail croît avec lui.
const BATCH: u32 = 2_000_000;
/// Au-delà, un corps n'est plus dans l'arbre, et son ombre redevient celle des cascades.
const BODIES: f32 = 5000.0;
/// En deçà, l'arbre d'un corps suit chacun de ses mouvements ; au-delà, un sur quatre.
const LIVELY: f32 = 1200.0;

/// Ce qu'un rayon accepte de rencontrer. Voir `trace.wgsl`.
const SOLIDS: u8 = 1;
const PLANTS: u8 = 2;
const LIT_SIGNS: u8 = 4;
/// Place de la scène et de la matière dans les pipelines à rayons. Voir `shaders::traced_model_shader`.
pub(super) const SCENE_SLOT: u32 = 1;
pub(super) const MATTER_SLOT: u32 = 4;

/// Ce morceau est décrit dans la table de ce qui bouge.
const MOVES: u32 = 0x80_0000;

const PAGES: u32 = 1024;
const PAINTINGS: u32 = 8192;

const FEATURES: wgpu::Features = wgpu::Features::EXPERIMENTAL_RAY_QUERY
    .union(wgpu::Features::TEXTURE_BINDING_ARRAY)
    .union(wgpu::Features::BUFFER_BINDING_ARRAY)
    .union(wgpu::Features::STORAGE_RESOURCE_BINDING_ARRAY)
    .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING)
    .union(wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY);

/// Ce qu'il faut demander à la carte, ou rien s'il en manque.
pub(super) fn features(adapter: &wgpu::Adapter) -> wgpu::Features {
    let limits = adapter.limits();
    let enough = limits.max_acceleration_structures_per_shader_stage >= 2
        && limits.max_binding_array_elements_per_shader_stage >= PAGES + PAINTINGS
        && limits.max_bind_groups >= 5;
    if enough && adapter.features().contains(FEATURES) { FEATURES } else { wgpu::Features::empty() }
}

pub(super) fn available(device: &wgpu::Device) -> bool {
    device.features().contains(FEATURES)
}

/// Ce que la géométrie doit permettre de plus pour que les rayons la lisent.
pub(super) fn readable(device: &wgpu::Device) -> wgpu::BufferUsages {
    if available(device) { wgpu::BufferUsages::BLAS_INPUT | wgpu::BufferUsages::STORAGE } else { wgpu::BufferUsages::empty() }
}

/// Un morceau de géométrie, tel que le shader le retrouve.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PieceRaw {
    /// Centre du modèle dans son repère, et son rayon.
    sphere: [f32; 4],
    vertices: u32,
    indices: u32,
    first_vertex: u32,
    first_index: u32,
    diffuse: u32,
    glow: u32,
    flags: u32,
    threshold: f32,
    emissive: f32,
    tint: [u8; 4],
    pad: [u32; 2],
}

/// Une instance que la physique ou une animation déplace.
struct Mover {
    group: u32,
    instance: u32,
    piece: u32,
    mask: u8,
}

/// L'arbre d'un morceau de corps, refait d'image en image.
struct Body {
    tree: wgpu::Blas,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
}

/// Les textures et les tampons qu'un groupe de liaison réunit, chacun à son rang.
struct Shelf<T> {
    ranks: HashMap<usize, u32>,
    items: Vec<T>,
}

impl<T> Default for Shelf<T> {
    fn default() -> Self {
        Self { ranks: HashMap::new(), items: Vec::new() }
    }
}

impl<T> Shelf<T> {
    /// Le rang de l'objet d'adresse `key`. Plein, il rend le premier : une mauvaise texture dans un
    /// reflet vaut mieux qu'un plantage.
    fn rank(&mut self, key: usize, most: u32, item: impl FnOnce() -> T) -> u32 {
        if let Some(&rank) = self.ranks.get(&key) {
            return rank;
        }
        if self.items.len() as u32 >= most {
            return 0;
        }
        let rank = self.items.len() as u32;
        self.items.push(item());
        self.ranks.insert(key, rank);
        rank
    }
}

/// Tout ce qui n'existe que l'option allumée.
struct Gear {
    layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::RenderPipeline; PIPELINE_COUNT],
    laid: [wgpu::RenderPipeline; 2],
    water: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    still: wgpu::Tlas,
    moving: wgpu::Tlas,
    still_pieces: wgpu::Buffer,
    moving_pieces: wgpu::Buffer,
    /// Les sommets et les indices de tous les corps, recopiés à la suite.
    body_vertices: wgpu::Buffer,
    body_indices: wgpu::Buffer,
    bind: Option<wgpu::BindGroup>,
    pages: Shelf<Arc<wgpu::Buffer>>,
    paintings: Shelf<wgpu::TextureView>,
    movers: Vec<Mover>,
    bodies: HashMap<u32, Body>,
    /// D'où le décor fixe a été vu, et de quel lieu.
    seen: Option<([f32; 3], u16)>,
    /// Il reste des modèles sans arbre.
    pending: bool,
    beat: u32,
}

pub(super) struct Tracer {
    pub level: u8,
    gear: Option<Box<Gear>>,
    /// Le décor a changé sans que l'œil bouge.
    pub stale: bool,
    layouts: [wgpu::BindGroupLayout; 4],
}

const INPUT: wgpu::BufferUsages = wgpu::BufferUsages::BLAS_INPUT.union(wgpu::BufferUsages::STORAGE).union(wgpu::BufferUsages::COPY_DST);
const TABLE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_DST);

fn buffer(device: &wgpu::Device, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size.next_multiple_of(256), usage, mapped_at_creation: false })
}

fn tree_of_trees(device: &wgpu::Device, label: &str, most: usize, still: bool) -> wgpu::Tlas {
    device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some(label),
        max_instances: most as u32,
        flags: if still { wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE } else { wgpu::AccelerationStructureFlags::PREFER_FAST_BUILD },
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    })
}

fn geometry_size(vertices: u32, indices: u32, opaque: bool) -> wgpu::BlasTriangleGeometrySizeDescriptor {
    wgpu::BlasTriangleGeometrySizeDescriptor {
        vertex_format: wgpu::VertexFormat::Float32x3,
        vertex_count: vertices,
        index_format: Some(wgpu::IndexFormat::Uint32),
        index_count: Some(indices),
        flags: if opaque { wgpu::AccelerationStructureGeometryFlags::OPAQUE } else { wgpu::AccelerationStructureGeometryFlags::empty() },
    }
}

fn tree(device: &wgpu::Device, label: &str, size: &wgpu::BlasTriangleGeometrySizeDescriptor, still: bool) -> wgpu::Blas {
    device.create_blas(
        &wgpu::CreateBlasDescriptor {
            label: Some(label),
            flags: if still { wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE } else { wgpu::AccelerationStructureFlags::PREFER_FAST_BUILD },
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        },
        wgpu::BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] },
    )
}

/// Trois lignes de quatre nombres, ce qu'attend la carte.
fn rows(m: &[[f32; 4]; 4]) -> [f32; 12] {
    std::array::from_fn(|i| m[i % 4][i / 4])
}

fn center(group: &DrawGroup) -> [f32; 4] {
    let [low, high] = group.bounds;
    let half: [f32; 3] = std::array::from_fn(|a| (high[a] - low[a]) * 0.5);
    let radius = half.iter().map(|h| h * h).sum::<f32>().sqrt();
    [low[0] + half[0], low[1] + half[1], low[2] + half[2], radius]
}

/// Ce que les rayons voient de ce lot, ou rien.
fn mask(group: &DrawGroup) -> Option<u8> {
    let flags = group.instances.first()?.flags;
    if group.particles.is_some() || group.cloud.is_some() || group.grass || group.fine.is_some() || group.veil || group.fabric.is_some() || group.num_indices < 3 {
        return None;
    }
    if !matches!(group.layer, Layer::Solid | Layer::Cutout) || group.blend == BlendMode::Additive {
        return None;
    }
    Some(match () {
        _ if group.unlit => LIT_SIGNS,
        _ if flags & shaders::MATERIAL_SWAY != 0 => PLANTS,
        _ => SOLIDS,
    })
}

impl DrawGroup {
    /// L'ombre de ce lot vient-elle encore des cascades, même sous les rayons ?
    pub(super) fn keeps_its_map(&self) -> bool {
        self.tree.is_none() || mask(self) != Some(SOLIDS)
    }
}

impl Tracer {
    /// `layouts` : l'image, la matière, les ombres, l'eau.
    pub fn new(layouts: [&wgpu::BindGroupLayout; 4]) -> Self {
        Self { level: 0, gear: None, stale: true, layouts: layouts.map(Clone::clone) }
    }

    /// La scène est-elle prête à recevoir des rayons ?
    pub fn ready(&self) -> bool {
        self.bind().is_some()
    }

    pub fn bind(&self) -> Option<&wgpu::BindGroup> {
        self.gear.as_ref().filter(|_| self.level > 0)?.bind.as_ref()
    }

    pub fn pipelines(&self) -> Option<(&[wgpu::RenderPipeline; PIPELINE_COUNT], &[wgpu::RenderPipeline; 2], &wgpu::RenderPipeline)> {
        let gear = self.gear.as_ref().filter(|gear| self.level > 0 && gear.bind.is_some())?;
        Some((&gear.pipelines, &gear.laid, &gear.water))
    }

    pub fn layout(&self) -> Option<&wgpu::BindGroupLayout> {
        self.gear.as_ref().map(|gear| &gear.layout)
    }

    pub fn forget(&mut self) {
        self.stale = true;
        if let Some(gear) = &mut self.gear {
            (gear.bind, gear.seen) = (None, None);
            gear.movers.clear();
            gear.bodies.clear();
            (gear.pages, gear.paintings) = Default::default();
            // Les arbres retiennent ceux des modèles : on les vide avec la scène.
            for world in [&mut gear.still, &mut gear.moving] {
                let all = world.get().len();
                if let Some(slots) = world.get_mut_slice(0..all) {
                    slots.fill(None);
                }
            }
        }
    }
}

impl Gear {
    fn new(device: &wgpu::Device, layouts: &[wgpu::BindGroupLayout; 4]) -> Self {
        let entry = |binding, ty, count: Option<u32>| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: count.and_then(std::num::NonZeroU32::new),
        };
        let world = wgpu::BindingType::AccelerationStructure { vertex_return: false };
        let table = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let painting = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Rayons"),
            entries: &[
                entry(0, world, None),
                entry(1, world, None),
                entry(2, table, None),
                entry(3, table, None),
                entry(4, table, Some(PAGES)),
                entry(5, painting, Some(PAINTINGS)),
                entry(6, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), None),
            ],
        });
        let [frame, matter, shadows, behind] = layouts;
        let pipeline_layout = |fourth: Option<&wgpu::BindGroupLayout>| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Rayons"),
                bind_group_layouts: &[Some(frame), Some(&layout), Some(shadows), fourth, Some(matter)],
                immediate_size: 0,
            })
        };
        let (plain, watery) = (pipeline_layout(None), pipeline_layout(Some(behind)));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shader modèle (rayons)"),
            source: wgpu::ShaderSource::Wgsl(shaders::traced_model_shader().into()),
        });
        // Le pilote met jusqu'à une seconde par pipeline : ils se compilent ensemble.
        use rayon::prelude::*;
        let mut built: Vec<wgpu::RenderPipeline> = (0..PIPELINE_COUNT + 3)
            .into_par_iter()
            .map(|i| match i.checked_sub(PIPELINE_COUNT) {
                None => {
                    let blend = [BlendMode::Opaque, BlendMode::Alpha, BlendMode::Additive][i % 3];
                    make_model_pipeline(device, &plain, &shader, blend, (i / 3) % 2 == 1, i >= 6, false)
                }
                Some(2) => make_model_pipeline(device, &watery, &shader, BlendMode::Opaque, true, false, true),
                Some(side) => super::cull::laid_pipeline(device, &plain, &shader, side == 1),
            })
            .collect();
        let water = built.pop().expect("l'eau vient en dernier");
        let laid: Vec<_> = built.drain(PIPELINE_COUNT..).collect();
        Self {
            layout,
            pipelines: built.try_into().expect("un pipeline par réglage"),
            laid: laid.try_into().expect("deux côtés"),
            water,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Ce que touche un rayon"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            still: tree_of_trees(device, "Décor fixe", 1024, true),
            moving: tree_of_trees(device, "Ce qui bouge", 1024, false),
            still_pieces: buffer(device, "Morceaux du décor", 4096, TABLE),
            moving_pieces: buffer(device, "Morceaux des corps", 4096, TABLE),
            body_vertices: buffer(device, "Sommets des corps", 1 << 20, INPUT),
            body_indices: buffer(device, "Indices des corps", 1 << 20, INPUT),
            bind: None,
            pages: Shelf::default(),
            paintings: Shelf::default(),
            movers: Vec::new(),
            bodies: HashMap::new(),
            seen: None,
            pending: false,
            beat: 0,
        }
    }

    fn gather_bind(&mut self, device: &wgpu::Device, blank: &wgpu::TextureView) {
        let mut pages = vec![self.body_vertices.as_entire_buffer_binding(), self.body_indices.as_entire_buffer_binding()];
        pages.extend(self.pages.items.iter().map(|page| page.as_entire_buffer_binding()));
        let mut paintings: Vec<&wgpu::TextureView> = self.paintings.items.iter().collect();
        if paintings.is_empty() {
            paintings.push(blank);
        }
        self.bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Rayons"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.still.as_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.moving.as_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.still_pieces.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.moving_pieces.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::BufferArray(&pages) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureViewArray(&paintings) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        }));
    }
}

/// Range `list` dans un arbre, agrandi au besoin. Rend `true` s'il a fallu le remplacer.
fn plant(device: &wgpu::Device, world: &mut wgpu::Tlas, list: Vec<wgpu::TlasInstance>, label: &str, still: bool) -> bool {
    let grown = list.len() > world.get().len();
    if grown {
        *world = tree_of_trees(device, label, (list.len() * 3 / 2).next_multiple_of(1024), still);
    }
    let all = world.get().len();
    let slots = world.get_mut_slice(0..all).expect("la longueur vient d'être lue");
    let count = list.len();
    for (slot, instance) in slots.iter_mut().zip(list) {
        *slot = Some(instance);
    }
    slots[count..].fill(None);
    grown
}

/// Réécrit une table, agrandie au besoin. Rend `true` s'il a fallu la remplacer.
fn write_table(device: &wgpu::Device, queue: &wgpu::Queue, table: &mut wgpu::Buffer, label: &str, bytes: &[u8]) -> bool {
    let grown = bytes.len() as u64 > table.size();
    if grown {
        *table = buffer(device, label, bytes.len() as u64 * 3 / 2, TABLE);
    }
    if !bytes.is_empty() {
        queue.write_buffer(table, 0, bytes);
    }
    grown
}

/// La lumière indirecte éteinte laisse les ombres et les reflets actifs.
/// Le niveau demandé reste en mémoire pour le prochain changement.
fn active_level(level: u8, ready: bool, bounce: bool) -> u8 {
    match (ready, bounce) {
        (false, _) => 0,
        (true, false) => level.min(MOST - 1),
        (true, true) => level,
    }
}

impl Renderer {
    pub(super) fn active_rays(&self) -> u8 {
        active_level(self.tracer.level, self.tracer.ready(), self.bounce.enabled)
    }

    pub fn rays_available(&self) -> bool {
        available(&self.device)
    }

    /// Choisit ce que les rayons calculent : 0 rien, puis ombres, reflets, lumière indirecte.
    pub fn set_rays(&mut self, level: u8) {
        let level = if available(&self.device) { level.min(MOST) } else { 0 };
        if level == self.tracer.level {
            return;
        }
        let (was, gathers) = (self.tracer.level, (self.tracer.level == MOST) != (level == MOST));
        self.tracer.level = level;
        if level == 0 {
            self.tracer.gear = None;
            for group in &mut self.groups {
                group.tree = None;
            }
        } else if self.tracer.gear.is_none() {
            let started = std::time::Instant::now();
            self.tracer.gear = Some(Box::new(Gear::new(&self.device, &self.tracer.layouts)));
            println!("[Rayons] Shaders prêts en {:.1?}.", started.elapsed());
        }
        self.tracer.stale = true;
        if (was == 0) != (level == 0) {
            self.shadows.apart = level > 0;
            self.shadows.allocate(&self.device, self.shadows.resolution);
            self.far_shadow = None;
        }
        if gathers {
            self.gatherer = match (level == MOST, self.tracer.layout()) {
                (true, Some(rays)) => Some(super::gather::Gatherer::new(&self.device, &self.tracer.layouts[0], rays)),
                _ => None,
            };
            self.targets.take();
            self.temporal.restart();
        }
    }

    /// Met la scène des rayons à jour, avant que rien ne soit dessiné.
    pub(super) fn trace_scene(&mut self) {
        if self.tracer.level == 0 {
            return;
        }
        let Some(mut gear) = self.tracer.gear.take() else { return };
        let eye = self.camera.position;
        let settled = gear.seen.is_some_and(|(at, place)| place == self.here && distance2(at, eye) < STEP * STEP);
        let mut rebind = gear.bind.is_none();
        if !settled || gear.pending || std::mem::take(&mut self.tracer.stale) {
            rebind |= self.survey(&mut gear, eye);
        }
        rebind |= self.follow(&mut gear, eye);
        if rebind {
            gear.gather_bind(&self.device, self.textures.blank());
        }
        self.tracer.gear = Some(gear);
    }

    /// Choisit le décor fixe, construit ce qui manque, et refait son arbre.
    fn survey(&mut self, gear: &mut Gear, eye: [f32; 3]) -> bool {
        let started = std::time::Instant::now();
        let arriving = gear.seen.is_none_or(|(at, place)| place != self.here || distance2(at, eye) > (8.0 * STEP).powi(2));
        // En arrivant, on construit tout : l'écran de chargement ou le noir d'une porte le cache.
        let mut budget = if arriving { u32::MAX } else { BUDGET };
        (gear.seen, gear.pending) = (Some((eye, self.here)), false);
        gear.movers.clear();
        let (mut pages, mut paintings) = (Shelf::default(), Shelf::default());
        paintings.rank(0, 1, || self.textures.blank().clone());
        let mut pieces: Vec<PieceRaw> = Vec::new();
        let mut instances: Vec<wgpu::TlasInstance> = Vec::new();
        let mut fresh: Vec<usize> = Vec::new();
        let mut chosen: Vec<u32> = Vec::new();

        for index in self.groups_at(self.here) {
            let group = &mut self.groups[index];
            if group.cast.is_some() {
                continue;
            }
            let Some(mask) = mask(group) else { continue };
            chosen.clear();
            for cluster in &group.clusters {
                let near = (distance2(cluster.center, eye).sqrt() - cluster.radius).max(0.0);
                if near > group.visible_to || (near > CLOSE && cluster.max_radius < near * SMALL) {
                    continue;
                }
                for at in cluster.range.start..cluster.range.end.min(group.active) {
                    let (center, radius) = group.instance_spheres[at];
                    let surface = (distance2(center, eye).sqrt() - radius).max(0.0);
                    let small = surface > CLOSE && radius < surface * SMALL;
                    if radius > 0.0 && !small && group.casts_at(surface, at, eye) && group.instances[at].model_matrix[0] != [0.0; 4] {
                        chosen.push(at as u32);
                    }
                }
            }
            if chosen.is_empty() {
                continue;
            }
            let triangles = group.num_indices / 3;
            if group.tree.is_none() {
                if triangles > budget {
                    gear.pending = true;
                    continue;
                }
                budget -= if budget == u32::MAX { 0 } else { triangles };
                let size = geometry_size(group.num_vertices, group.num_indices, !group.alpha_tested);
                group.tree = Some(tree(&self.device, "Modèle", &size, true));
                fresh.push(index);
            }
            let first = &group.instances[chosen[0] as usize];
            let [vertices, indices] = group.vertex_buffer.pages_with(&group.index_buffer);
            let [diffuse, glow] = self.textures.views_of(&group.texture);
            let command = group.command(0..1, super::meshes::Detail::Whole);
            let piece = pieces.len() as u32;
            pieces.push(PieceRaw {
                sphere: center(group),
                // Les deux premiers tampons sont ceux des corps.
                vertices: 2 + pages.rank(Arc::as_ptr(vertices) as usize, PAGES - 2, || vertices.clone()),
                indices: 2 + pages.rank(Arc::as_ptr(indices) as usize, PAGES - 2, || indices.clone()),
                first_vertex: command.base_vertex as u32,
                first_index: command.first_index,
                diffuse: paintings.rank(Arc::as_ptr(&group.texture) as usize, PAINTINGS, || diffuse),
                glow: match first.flags & shaders::MATERIAL_GLOW != 0 {
                    true => paintings.rank(Arc::as_ptr(&group.texture) as usize + 1, PAINTINGS, || glow),
                    false => 0,
                },
                flags: first.flags,
                threshold: first.alpha_threshold,
                emissive: first.emissive,
                tint: first.tint,
                pad: [0; 2],
            });
            let solid = group.tree.as_ref().expect("bâti à l'instant");
            for &at in &chosen {
                let moves = group.mobile.get(at as usize).is_some_and(|&body| body != super::props::FIXED) || !group.base_models.is_empty();
                if moves {
                    gear.movers.push(Mover { group: index as u32, instance: at, piece, mask });
                } else {
                    instances.push(wgpu::TlasInstance::new(solid, rows(&group.instances[at as usize].model_matrix), piece, mask));
                }
            }
        }

        let total: u32 = fresh.iter().map(|&index| self.groups[index].num_indices / 3).sum();
        let count = instances.len();
        let mut rebind = plant(&self.device, &mut gear.still, instances, "Décor fixe", true);
        rebind |= write_table(&self.device, &self.queue, &mut gear.still_pieces, "Morceaux du décor", bytemuck::cast_slice(&pieces));
        rebind |= pages.ranks != gear.pages.ranks || paintings.ranks != gear.paintings.ranks;
        (gear.pages, gear.paintings) = (pages, paintings);

        // Par paquets : la mémoire de travail d'un envoi est celle de tous ses arbres réunis.
        let mut rest = fresh.as_slice();
        loop {
            let (mut taken, mut triangles) = (0, 0);
            while taken < rest.len() && triangles < BATCH {
                triangles += self.groups[rest[taken]].num_indices / 3;
                taken += 1;
            }
            let (now, later) = rest.split_at(taken);
            let sizes: Vec<_> = now
                .iter()
                .map(|&index| {
                    let group = &self.groups[index];
                    geometry_size(group.num_vertices, group.num_indices, !group.alpha_tested)
                })
                .collect();
            let entries: Vec<_> = now
                .iter()
                .zip(&sizes)
                .map(|(&index, size)| {
                    let group = &self.groups[index];
                    let [vertices, indices] = group.vertex_buffer.pages_with(&group.index_buffer);
                    let command = group.command(0..1, super::meshes::Detail::Whole);
                    build(group.tree.as_ref().expect("créé plus haut"), size, vertices, command.base_vertex as u32, indices, command.first_index)
                })
                .collect();
            let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("Arbres du décor") });
            encoder.build_acceleration_structures(&entries, later.is_empty().then_some(&gear.still));
            self.queue.submit(std::iter::once(encoder.finish()));
            rest = later;
            if rest.is_empty() {
                break;
            }
        }
        if arriving {
            println!(
                "[Rayons] {count} pièces fixes et {} mobiles, {} modèles ({total} triangles bâtis), {} textures, en {:.1?}.",
                gear.movers.len(), pieces.len(), gear.paintings.items.len(), started.elapsed()
            );
        }
        rebind
    }

    /// Pose ce qui bouge où il est maintenant.
    fn follow(&mut self, gear: &mut Gear, eye: [f32; 3]) -> bool {
        gear.beat = gear.beat.wrapping_add(1);
        let mut instances: Vec<wgpu::TlasInstance> = Vec::with_capacity(gear.movers.len() + 64);
        for mover in &gear.movers {
            let Some(group) = self.groups.get(mover.group as usize) else { continue };
            let (Some(instance), Some(tree)) = (group.instances.get(mover.instance as usize), &group.tree) else { continue };
            if group.instance_spheres[mover.instance as usize].1 > 0.0 && instance.model_matrix[0] != [0.0; 4] {
                instances.push(wgpu::TlasInstance::new(tree, rows(&instance.model_matrix), mover.piece, mover.mask));
            }
        }

        // Les corps d'abord mesurés : leurs deux tampons ne doivent pas changer en cours de route.
        let mut cast: Vec<(u32, u32)> = Vec::new();
        let (mut vertices, mut indices) = (0u64, 0u64);
        for (slot, &index) in self.cast.iter().enumerate() {
            let Some(group) = self.groups.get(index as usize) else { continue };
            let (center, radius) = group.instance_spheres[0];
            let seen = group.active > 0 && group.location == self.here && group.num_vertices > 0 && radius > 0.0;
            if seen && mask(group) == Some(SOLIDS) && distance2(center, eye) < BODIES * BODIES {
                cast.push((slot as u32, index));
                vertices += u64::from(group.num_vertices);
                indices += u64::from(group.num_indices);
            }
        }
        const STRIDE: u64 = std::mem::size_of::<ModelVertex>() as u64;
        let mut rebind = false;
        for (held, need, label) in [
            (&mut gear.body_vertices, vertices * STRIDE, "Sommets des corps"),
            (&mut gear.body_indices, indices * 4, "Indices des corps"),
        ] {
            if held.size() < need {
                *held = buffer(&self.device, label, need * 3 / 2, INPUT);
                rebind = true;
            }
        }

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("Arbres de ce qui bouge") });
        let mut pieces: Vec<PieceRaw> = Vec::with_capacity(cast.len());
        let mut renewed: Vec<(u32, u32, u32)> = Vec::new();
        let (mut first_vertex, mut first_index) = (0u32, 0u32);
        for &(slot, index) in &cast {
            let group = &mut self.groups[index as usize];
            let [held_vertices, held_indices] = group.vertex_buffer.pages_with(&group.index_buffer);
            let (bytes, words) = (u64::from(group.num_vertices) * STRIDE, u64::from(group.num_indices) * 4);
            encoder.copy_buffer_to_buffer(held_vertices, 0, &gear.body_vertices, u64::from(first_vertex) * STRIDE, bytes);
            encoder.copy_buffer_to_buffer(held_indices, 0, &gear.body_indices, u64::from(first_index) * 4, words);
            let size = geometry_size(group.num_vertices, group.num_indices, !group.alpha_tested);
            let fits = gear.bodies.get(&slot).is_some_and(|body| body.size == size);
            if !fits {
                gear.bodies.insert(slot, Body { tree: tree(&self.device, "Corps", &size, false), size });
            }
            if !fits || distance2(group.instance_spheres[0].0, eye) < LIVELY * LIVELY || (gear.beat + slot) % 4 == 0 {
                renewed.push((slot, first_vertex, first_index));
            }
            // Les cascades n'ont plus à porter l'ombre de ce corps.
            group.tree = Some(gear.bodies[&slot].tree.clone());
            let instance = &group.instances[0];
            // Les visages ont chacun leur texture, qui n'est peut-être pas encore au tableau.
            let key = Arc::as_ptr(&group.texture) as usize;
            let known = gear.paintings.items.len();
            let diffuse = gear.paintings.rank(key, PAINTINGS, || {
                let [diffuse, _] = self.textures.views_of(&group.texture);
                diffuse
            });
            rebind |= gear.paintings.items.len() != known;
            instances.push(wgpu::TlasInstance::new(&gear.bodies[&slot].tree, rows(&instance.model_matrix), MOVES | pieces.len() as u32, SOLIDS));
            pieces.push(PieceRaw {
                sphere: center(group),
                vertices: 0,
                indices: 1,
                first_vertex,
                first_index,
                diffuse,
                glow: 0,
                // Un visage qui luirait sans sa carte brillerait en entier.
                flags: instance.flags & !shaders::MATERIAL_GLOW,
                threshold: instance.alpha_threshold,
                emissive: 0.0,
                tint: instance.tint,
                pad: [0; 2],
            });
            first_vertex += group.num_vertices;
            first_index += group.num_indices;
        }
        // Un corps sorti de l'arbre retrouve son ombre des cascades.
        if gear.bodies.len() != cast.len() {
            gear.bodies.retain(|slot, _| cast.binary_search_by_key(slot, |&(slot, _)| slot).is_ok());
            for (slot, &index) in self.cast.iter().enumerate() {
                if !gear.bodies.contains_key(&(slot as u32)) && let Some(group) = self.groups.get_mut(index as usize) {
                    group.tree = None;
                }
            }
        }

        rebind |= write_table(&self.device, &self.queue, &mut gear.moving_pieces, "Morceaux des corps", bytemuck::cast_slice(&pieces));
        rebind |= plant(&self.device, &mut gear.moving, instances, "Ce qui bouge", false);
        let entries: Vec<_> = renewed
            .iter()
            .map(|(slot, first_vertex, first_index)| {
                let body = &gear.bodies[slot];
                build(&body.tree, &body.size, &gear.body_vertices, *first_vertex, &gear.body_indices, *first_index)
            })
            .collect();
        encoder.build_acceleration_structures(&entries, std::iter::once(&gear.moving));
        self.queue.submit(std::iter::once(encoder.finish()));
        rebind
    }
}

fn build<'a>(
    tree: &'a wgpu::Blas, size: &'a wgpu::BlasTriangleGeometrySizeDescriptor,
    vertices: &'a wgpu::Buffer, first_vertex: u32, indices: &'a wgpu::Buffer, first_index: u32,
) -> wgpu::BlasBuildEntry<'a> {
    wgpu::BlasBuildEntry {
        blas: tree,
        geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
            size,
            vertex_buffer: vertices,
            first_vertex,
            vertex_stride: std::mem::size_of::<ModelVertex>() as u64,
            index_buffer: Some(indices),
            first_index: Some(first_index),
            transform_buffer: None,
            transform_buffer_offset: None,
        }]),
    }
}

/// Les réglages que le shader partage avec ce module.
pub(super) fn shader() -> String {
    format!(
        "const LAMP_FIXTURE: f32 = {:?};\nconst LAMP_FIXTURE_MARGIN: f32 = {:?};\n\
         const SUN_WIDTH: f32 = 0.006;\nconst SUN_REACH: f32 = 40000.0;\nconst LAMP_WIDTH: f32 = 4.0;\n\
         const MIRROR_REACH: f32 = 30000.0;\nconst MIRROR_ROUGHEST: f32 = 0.6;\n{}",
        super::lamps::FIXTURE,
        super::lamps::FIXTURE_MARGIN,
        include_str!("trace.wgsl"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les deux shaders à rayons passent la validation de naga, sans carte graphique.
    #[test]
    fn the_ray_shaders_are_valid() {
        use wgpu::naga::{front::wgsl, valid};
        let needs = valid::Capabilities::all();
        for (name, source) in [("modèle", shaders::traced_model_shader()), ("lumière indirecte", shaders::gather_shader())] {
            let module = wgsl::parse_str(&source)
                .unwrap_or_else(|e| panic!("{name} : {}", e.emit_to_string(&source)));
            valid::Validator::new(valid::ValidationFlags::all(), needs)
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name} : {}", e.emit_to_string(&source)));
        }
    }

    #[test]
    fn a_matrix_by_columns_becomes_three_rows() {
        let mut m = shaders::InstanceRaw::default().model_matrix;
        m[3] = [7.0, 8.0, 9.0, 1.0];
        m[1][0] = 5.0;
        assert_eq!(rows(&m), [1.0, 5.0, 0.0, 7.0, 0.0, 1.0, 0.0, 8.0, 0.0, 0.0, 1.0, 9.0]);
    }

    #[test]
    fn a_shelf_gives_each_thing_one_rank_and_never_overflows() {
        let mut shelf = Shelf::default();
        assert_eq!([10, 20, 10, 30, 20].map(|key| shelf.rank(key, 2, || key)), [0, 1, 0, 0, 1]);
        assert_eq!(shelf.items, [10, 20]);
    }

    #[test]
    fn disabling_indirect_light_skips_gathering_but_keeps_shadows_and_reflections() {
        for (chosen, without) in [(0, 0), (1, 1), (2, 2), (3, 2)] {
            assert_eq!(active_level(chosen, true, false), without);
            assert_eq!(active_level(chosen, true, true), chosen);
            for enabled in [false, true] {
                assert_eq!(active_level(chosen, false, enabled), 0);
            }
        }
    }

    /// Le shader relit la table par mots de quatre octets.
    #[test]
    fn a_piece_is_as_long_as_the_shader_reads_it() {
        assert_eq!(std::mem::size_of::<PieceRaw>(), 64);
        assert_eq!(std::mem::size_of::<ModelVertex>(), 36);
    }
}
