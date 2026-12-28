//! Rochers et contact de l'herbe au sol. Le relief et l'empreinte d'occlusion restent en coordonnées
//! monde. Seule la fenêtre autour de la caméra voyage au GPU, par pas de 512 unités.
use super::{
    DrawGroup, GroupUpload, Layer, ModelVertex, Renderer, sculpt,
    shaders::{self, InstanceRaw},
    world::{Placement, grass::Lawn, transform_point},
};
use crate::{
    formats::nif::{BlendMode, NifMaterial, NifSubMesh, SubMeshAnimation, refine::ULTRA},
    game::terrain::HeightField,
};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc};

// Les bits hauts codent aussi la perfusion, exclusivement pour les instances SKIN.
// Le shader distingue les deux avant de décoder ROCK.
pub(super) const ROCK: u32 = 1 << 10;
const GRAVEL: u32 = 1 << 11;
/// Une bande de gravats, voir [`is_rubble`]. Seul, le second bit est celui des sols.
pub(super) const RUBBLE: u32 = ROCK | super::shaders::MATERIAL_BORDER;
const TILE: f32 = 512.;
const SIDE: usize = 512;
const GRID: usize = 17;
const MISSING: f32 = -1.0e6;
type Tile = (i32, i32);
type Vec3 = [f32; 3];
/// Un texel de l'empreinte : sa tuile, et sa place dedans.
type Contact = (Tile, [u8; 2]);
/// Une pièce de roche, les références qui la posent et sa texture.
pub(super) type Rocks<'a> = (&'a NifSubMesh, &'a [Placement], Arc<wgpu::BindGroup>);

pub(super) fn is_rock(path: &str) -> bool {
    let path = path.to_ascii_lowercase().replace('/', "\\");
    let path = path.strip_prefix("meshes\\").unwrap_or(&path);
    (path.starts_with("landscape\\nv_rocks\\") || path.starts_with("landscape\\rocks\\"))
        && !["entrance", "door", "marker", "trigger"]
            .iter()
            .any(|key| path.contains(key))
}

/// Les gravats au bord des routes, sous les ponts et sur les autoroutes.
///
/// Le jeu y étire une seule image sur 1 116 à 1 238 unités, quand le bitume voisin en couvre 412 :
/// même en 2K, elle reste presque trois fois plus floue que lui. Le shader lui rajoute de près un
/// grain, pris dans la même image.
pub(super) fn is_rubble(material: &NifMaterial) -> bool {
    // Le nom d'une matière porte aussi celui de sa carte de normales.
    let image = super::texture::material_paths(material.diffuse.as_deref().unwrap_or_default()).0;
    image.to_ascii_lowercase().ends_with("concretemetalbase02.dds")
}

/// Vrai pour la roche elle-même, faux pour ce que le même modèle étale autour d'elle.
///
/// Relevé sur les 235 pièces des modèles de `is_rock` dans la Mojave : 9 948 placements portent
/// `RockCanyonRubble01`, une nappe de gravats de quelques unités d'épaisseur qui raccorde le
/// rocher au terrain. Elle est tout entière au ras du sol : la poussière du pied la recouvrait
/// d'un sable uni au bord net. Les roches enneigées et immergées gardent aussi leur matériau,
/// le sable du désert n'ayant rien à y faire.
pub(super) fn is_stone(material: &NifMaterial) -> bool {
    material.diffuse.as_deref().is_some_and(|path| {
        let path = path.to_ascii_lowercase();
        !["rubble", "gravel", "moss", "pebbles", "frosted", "snow", "underwater"]
            .iter()
            .any(|key| path.contains(key))
    })
}

pub(super) fn binding(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable },
        },
        count: None,
    }
}

fn tile(x: f32, y: f32) -> Tile {
    ((x / TILE).floor() as i32, (y / TILE).floor() as i32)
}

/// Points du contact ramenés à une grille de 4 unités. Un texel par point,
/// quelle que soit la densité de triangles du modèle source.
#[derive(Default)]
pub(super) struct Footprints {
    bins: HashMap<Tile, Vec<[u8; 2]>>,
    /// Les éclats, rangés par texture de la roche dont ils viennent.
    gravel: Vec<(Arc<wgpu::BindGroup>, Vec<InstanceRaw>)>,
}

impl Footprints {
    /// Les contacts de toutes les pierres de la zone.
    ///
    /// Chaque référence se calcule seule, les cœurs se les partagent : sur la carte entière,
    /// soixante mille références donnent seize millions de points, et le parcours en série
    /// ajoutait 1,6 s au chargement. `collect` garde l'ordre, donc les mêmes graviers à chaque
    /// partie.
    pub(super) fn gather(ground: &HeightField, rocks: &[Rocks]) -> Self {
        let mut all = Self::default();
        if ground.is_empty() {
            return all;
        }
        for (mesh, placements, texture) in rocks {
            let traces: Vec<_> = placements
                .par_iter()
                .map(|&(pos, rot, scale)| {
                    let raw = shaders::create_instance_raw(pos, rot, scale, 0., 0);
                    trace(ground, &mesh.positions, &mesh.indices, &raw)
                })
                .collect();
            let mut shards = Vec::new();
            for (points, mut stones) in traces {
                shards.append(&mut stones);
                for run in points.chunk_by(|a, b| a.0 == b.0) {
                    all.bins.entry(run[0].0).or_default().extend(run.iter().map(|p| p.1));
                }
            }
            if shards.is_empty() {
                continue;
            }
            match all.gravel.iter_mut().find(|(known, _)| Arc::ptr_eq(known, texture)) {
                Some((_, list)) => list.append(&mut shards),
                None => all.gravel.push((texture.clone(), shards)),
            }
        }
        all
    }

    pub(super) fn mount(mut self, renderer: &mut Renderer, heights: HeightField) {
        for bin in self.bins.values_mut() {
            bin.sort_unstable();
            bin.dedup();
        }
        let count = self.bins.values().map(Vec::len).sum::<usize>();
        println!(
            "[Rochers] {count} points de contact, {} graviers.",
            self.gravel.iter().map(|(_, list)| list.len()).sum::<usize>()
        );
        renderer.rocks.bins = self.bins;
        renderer.set_ground(0, heights.clone());
        renderer.rocks.ground = Some(heights);
        renderer.rocks.last = None;
        for (texture, list) in self.gravel {
            for shape in 0..SHAPES {
                let instances: Vec<_> =
                    list.iter().copied().skip(shape).step_by(SHAPES).collect();
                let instance_spheres = instances
                    .iter()
                    .map(|s| {
                        let [x, y, z, _] = s.model_matrix[3];
                        ([x, y, z], 7.)
                    })
                    .collect();
                let (vertices, indices) = pebble(shape as u32);
                renderer.add_group(GroupUpload {
                    vertices,
                    indices,
                    texture: texture.clone(),
                    blend: BlendMode::Opaque,
                    layer: Layer::Solid,
                    two_sided: false,
                    instances,
                    instance_spheres,
                    mobile: vec![],
                    particles: None,
                    animation: SubMeshAnimation::default(),
                    visible_from: 0.,
                    visible_to: 710.,
                    fade_band: 210.,
                    location: 0,
                });
            }
        }
    }
}

/// Intersecter chaque triangle avec le terrain échantillonné à ses sommets.
/// Les contacts sont indépendants du pivot du NIF, notamment sur les amas.
///
/// Rend les points de contact, rangés et sans doublon, et les éclats semés le long.
fn trace(
    ground: &HeightField,
    vertices: &[Vec3],
    indices: &[u32],
    raw: &InstanceRaw,
) -> (Vec<Contact>, Vec<InstanceRaw>) {
    let mut contacts: Vec<Contact> = Vec::new();
    let local = |v: f32| (v.rem_euclid(TILE) / 4.).floor().min(127.) as u8;
    let mut shards = Vec::new();
    let points: Vec<_> = vertices
        .iter()
        .map(|&v| {
            let p = transform_point(&raw.model_matrix, v);
            let d = p[2] - ground.surface_at(p[0], p[1])?;
            Some((p, d))
        })
        .collect();
    let mut seed =
        raw.model_matrix[3][0].to_bits() ^ raw.model_matrix[3][1].to_bits().rotate_left(15);
    let mut rand = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216.
    };
    let mut remaining = 10;
    let mut spacing = rand() * 65.;
    for tri in indices.chunks_exact(3) {
        let at = |i: usize| points.get(tri[i] as usize).copied().flatten();
        let (Some(a), Some(b), Some(c)) = (at(0), at(1), at(2)) else {
            continue;
        };
        let mut line = [[0.; 2]; 2];
        let mut count = 0;
        for ((p, h), (q, k)) in [(a, b), (b, c), (c, a)] {
            if (h > 0.) == (k > 0.) {
                continue;
            }
            let f = h / (h - k);
            line[count] = std::array::from_fn(|i| p[i] + (q[i] - p[i]) * f);
            count += 1;
        }
        if count != 2 {
            continue;
        }
        let [[x, y], [u, v]] = line;
        let len = (u - x).hypot(v - y);
        let steps = (len / 5.).ceil().clamp(1., 128.) as usize;
        for i in 0..steps {
            let t = (i as f32 + 0.5) / steps as f32;
            let (x, y) = (x + (u - x) * t, y + (v - y) * t);
            contacts.push((tile(x, y), [local(x), local(y)]));
        }
        spacing -= len;
        if remaining == 0 || spacing > 0. {
            continue;
        }
        spacing = 42. + rand() * 85.;
        remaining -= 1;
        let t = rand();
        let radius = 1.5 + rand() * 4.6;
        // Une distribution concentrée au pied du rocher, avec quelques éclats isolés.
        let distance = 5. + rand().powi(2) * 55.;
        let angle = rand() * std::f32::consts::TAU;
        let x = x + (u - x) * t + distance * angle.cos();
        let y = y + (v - y) * t + distance * angle.sin();
        let Some(z) = ground.surface_at(x, y) else {
            continue;
        };
        if ![(radius, 0.), (-radius, 0.), (0., radius), (0., -radius)]
            .into_iter()
            .all(|(dx, dy)| {
                ground
                    .surface_at(x + dx, y + dy)
                    .is_some_and(|h| (z - h).abs() < radius * 0.52)
            })
        {
            continue;
        }
        let mut stone = shaders::create_instance_raw(
            [x, y, z],
            [rand() * 0.4, rand() * 0.5, rand() * std::f32::consts::TAU],
            radius,
            0.,
            GRAVEL,
        );
        // La texture donne la couleur de la roche ; la teinte ne fait que varier d'un éclat à
        // l'autre, un peu plus chaude que la pierre pour la poussière qui s'y dépose.
        let tint = 0.72 + rand() * 0.28;
        let [r, g, b] = [255., 238., 212.].map(|c| (c * tint) as u8);
        stone.tint = [r, g, b, 255];
        shards.push(stone);
    }
    contacts.sort_unstable();
    contacts.dedup();
    (contacts, shards)
}

/// Silhouettes d'éclats différentes : tournées au hasard, trois suffisent à ne pas se répéter.
const SHAPES: usize = 3;

/// Éclat irrégulier : un icosaèdre aplati, bosselé sommet par sommet, le tiers bas enterré. Les
/// normales par face gardent les cassures franches.
fn pebble(shape: u32) -> (Vec<ModelVertex>, Vec<u32>) {
    let phi = (1. + 5.0_f32.sqrt()) / 2.;
    let vertices: [Vec3; 12] = [
        [-1., phi, 0.], [1., phi, 0.], [-1., -phi, 0.], [1., -phi, 0.],
        [0., -1., phi], [0., 1., phi], [0., -1., -phi], [0., 1., -phi],
        [phi, 0., -1.], [phi, 0., 1.], [-phi, 0., -1.], [-phi, 0., 1.],
    ];
    const FACES: [[usize; 3]; 20] = [
        [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11],
        [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
        [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9],
        [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
    ];
    let corners: Vec<Vec3> = vertices
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let [x, y, z] = super::camera::vec3_normalize(c);
            let bump = 0.68 + 0.42 * ((i as f32 * 12.9898 + shape as f32 * 78.233).sin() * 43758.547).rem_euclid(1.);
            [x * bump, y * bump * 0.78, z * bump * 0.62 + 0.16]
        })
        .collect();
    let mut vertices = Vec::with_capacity(FACES.len() * 3);
    for face in FACES {
        let [p, q, r] = face.map(|i| corners[i]);
        let side = |v: Vec3| std::array::from_fn(|k| v[k] - p[k]);
        let normal = super::camera::vec3_normalize(super::camera::vec3_cross(side(q), side(r)));
        for position in [p, q, r] {
            vertices.push(ModelVertex {
                position,
                normal,
                // Un éclat ne montre qu'un douzième de la texture : sa matière, pas ses strates.
                uv: [
                    0.31 * shape as f32 + (position[0] + position[2]) * 0.04,
                    0.17 * shape as f32 + (position[1] + position[2]) * 0.04,
                ],
                color: shaders::OPAQUE_WHITE,
            });
        }
    }
    let indices = (0..vertices.len() as u32).collect();
    (vertices, indices)
}

pub(super) struct Field {
    pub height_view: wgpu::TextureView,
    pub contact_view: wgpu::TextureView,
    height: wgpu::Texture,
    contact: wgpu::Texture,
    last: Option<(Tile, u8)>,
    ground: Option<HeightField>,
    bins: HashMap<Tile, Vec<[u8; 2]>>,
}

impl Field {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let make = |side: usize, format, label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: side as u32,
                    height: side as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let height = make(
            GRID,
            wgpu::TextureFormat::R32Float,
            "Relief sous les rochers",
        );
        let contact = make(SIDE, wgpu::TextureFormat::R8Unorm, "Empreintes des rochers");
        Self {
            height_view: height.create_view(&Default::default()),
            contact_view: contact.create_view(&Default::default()),
            height,
            contact,
            last: None,
            ground: None,
            bins: HashMap::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.last = None;
        self.ground = None;
        self.bins.clear();
    }

    pub(super) fn update(&mut self, queue: &wgpu::Queue, eye: Vec3, groups: &[DrawGroup], lawn: Lawn) {
        let Some(ground) = self.ground.as_ref() else {
            return;
        };
        let key = tile(eye[0], eye[1]);
        if self.last == Some((key, lawn.level)) {
            return;
        }
        self.last = Some((key, lawn.level));
        // Une marge de 768 unités, au-delà des 700 unités où le détail s'éteint.
        let origin = [key.0 as f32 * TILE - 768., key.1 as f32 * TILE - 768.];
        let mut h = [MISSING; GRID * GRID];
        for (i, p) in h.iter_mut().enumerate() {
            let x = origin[0] + (i % GRID) as f32 * 128.;
            let y = origin[1] + (i / GRID) as f32 * 128.;
            *p = ground.height_at(x, y).unwrap_or(MISSING);
        }
        let mut ao = vec![0; SIDE * SIDE];
        for dy in -2..=2 {
            for dx in -2..=2 {
                if let Some(bin) = self.bins.get(&(key.0 + dx, key.1 + dy)) {
                    for &[x, y] in bin {
                        imprint(
                            &mut ao,
                            192 + dx * 128 + i32::from(x),
                            192 + dy * 128 + i32::from(y),
                        );
                    }
                }
            }
        }
        // Les grappes délimitent déjà le semis. Seules celles qui touchent la fenêtre
        // sont à ouvrir, même quand toute la carte se trouve en mémoire.
        for group in groups.iter().filter(|g| g.grass && g.location == 0) {
            for c in &group.clusters {
                if (0..2).any(|k| (c.center[k] - origin[k] - 1024.).abs() > 1024. + c.radius + 56.) {
                    continue;
                }
                for i in c.range.clone() {
                    if group.instance_spheres[i].1 > 0. {
                        tuft(&mut ao, origin, group.bounds, &group.instances[i], lawn);
                    }
                }
            }
        }
        let upload = |texture: &wgpu::Texture, data: &[u8], pitch: u32| {
            queue.write_texture(
                texture.as_image_copy(),
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
                texture.size(),
            )
        };
        upload(&self.height, bytemuck::cast_slice(&h), GRID as u32 * 4);
        upload(&self.contact, &ao, SIDE as u32);
    }
}

/// Une touffe retire un peu de lumière ambiante au sol sous ses brins, même quand
/// leurs ombres sont plus petites qu'un texel. Le pied suit le semis, jamais le vent.
fn tuft(map: &mut [u8], origin: [f32; 2], [lo, hi]: [Vec3; 2], raw: &InstanceRaw, lawn: Lawn) {
    // L'empreinte s'éteint à 700 unités. Ne pas la laisser seule si le joueur
    // a supprimé cette couche ou demandé une portée d'herbe encore plus courte.
    if !lawn.casts(raw.lod_fade, 700.) {
        return;
    }
    let m = &raw.model_matrix;
    let center = transform_point(m, [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]]);
    let [x, y] = [0, 1].map(|i| (center[i] - origin[i]) * 0.25 - 0.5);
    if [x, y].iter().any(|p| !(-14.0..SIDE as f32 + 14.0).contains(p)) {
        return;
    }
    // Le semis ne tourne qu'autour de la verticale. Garder son échelle et son
    // orientation, y compris pour une plante qui tient sur un seul panneau.
    let scale = m[0][0].hypot(m[0][1]);
    if scale <= f32::EPSILON {
        return;
    }
    let (cos, sin) = (m[0][0] / scale, m[0][1] / scale);
    let [rx, ry] = [0, 1].map(|i| ((hi[i] - lo[i]) * scale * 0.15).clamp(2., 14.));
    let shade = ((hi[2] - lo[2]) * scale * 2.8).min(183.);
    let radius = rx.max(ry);
    let span = |c: f32| (c - radius).ceil().max(0.) as i32..=(c + radius).floor().min(SIDE as f32 - 1.) as i32;
    for j in span(y) {
        for i in span(x) {
            let (dx, dy) = (i as f32 - x, j as f32 - y);
            let u = (cos * dx + sin * dy) / rx;
            let v = (cos * dy - sin * dx) / ry;
            let weight = (1. - u * u - v * v).max(0.);
            let a = &mut map[j as usize * SIDE + i as usize];
            *a = (*a).max((shade * weight * weight) as u8);
        }
    }
}

// Prendre le maximum pour que deux facettes voisines ne noircissent pas deux fois le sol.
fn imprint(map: &mut [u8], x: i32, y: i32) {
    // À cinq texels, (1 - 25/27)³ × 255 tombe sous 1. Les neuf lignes
    // qui restent se répètent au pied de chaque rocher.
    static STAMP: std::sync::LazyLock<[[u8; 9]; 9]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|j| std::array::from_fn(|i| {
            let d2 = (i as i32 - 4).pow(2) + (j as i32 - 4).pow(2);
            let weight = (1. - d2 as f32 / 27.).max(0.).powi(3);
            (weight * 255.) as u8
        }))
    });
    let stamp = &*STAMP;
    if (4..SIDE as i32 - 4).contains(&x) && (4..SIDE as i32 - 4).contains(&y) {
        let start = (y as usize - 4) * SIDE + x as usize - 4;
        for (row, weights) in map[start..].chunks_mut(SIDE).zip(stamp) {
            let target = &mut row[..9];
            for i in 0..9 {
                target[i] = target[i].max(weights[i]);
            }
        }
        return;
    }
    for j in (y - 4).max(0)..=(y + 4).min(SIDE as i32 - 1) {
        let weights = &stamp[(j - y + 4) as usize];
        for i in (x - 4).max(0)..=(x + 4).min(SIDE as i32 - 1) {
            let a = &mut map[j as usize * SIDE + i as usize];
            *a = (*a).max(weights[(i - x + 4) as usize]);
        }
    }
}

/// Où la version de près commence à céder la place, et sur quelle largeur. Même seuil et même bande pour
/// les deux versions, y compris dans les ombres. Taillée au palier « Ultra », une roche garde son volume
/// jusqu'à trente mètres.
/// `solid_until` est la distance où la roche elle-même commence à s'effacer : le relais doit être fini.
pub(super) fn reach(level: u8, solid_until: f32) -> Option<(f32, f32)> {
    let far = (level >= ULTRA).then_some((1700., 400.));
    far.into_iter().chain([(525., 175.)]).find(|(start, band)| start + band <= solid_until)
}

/// De combien une version de près dépasse au plus de l'original.
pub(super) const SWELL: f32 = 12.;

/// La largeur du relais qui commence à `from`.
pub(super) fn band(from: f32) -> f32 {
    if from > 1000. { 400. } else { 175. }
}

/// Une version de près : ses sommets et ses triangles.
pub(super) type Close = (Vec<ModelVertex>, Vec<u32>);

/// Au palier « Ultra », tailler les roches d'une zone prend une seconde sur un seul cœur. Elles le sont
/// toutes ensemble avant le montage, rangées par modèle et par pièce.
pub(super) fn carve_all<'a>(models: impl IndexedParallelIterator<Item = (&'a str, &'a [NifSubMesh])>, level: u8) -> HashMap<(usize, usize), Close> {
    if level < ULTRA {
        return HashMap::new();
    }
    models.enumerate().filter(|(_, (path, _))| is_rock(path)).flat_map_iter(|(number, (_, shapes))| {
        shapes.iter().enumerate().filter(|(_, s)| is_stone(&s.material) && s.indices.len() <= 24_000).map(move |(part, s)| {
            ((number, part), near(&super::world::build_vertices_swaying(s, super::world::Sway::None), &s.indices, (shapes, part), level))
        })
    }).collect()
}

/// Le maillage de près de la pièce `part` d'une roche, à la finesse `level`.
pub(super) fn near(vertices: &[ModelVertex], indices: &[u32], (shapes, part): (&[NifSubMesh], usize), level: u8) -> (Vec<ModelVertex>, Vec<u32>) {
    match level >= ULTRA {
        true => {
            let others = shapes.iter().enumerate().filter(|(rank, s)| *rank != part && !is_stone(&s.material)).map(|(_, s)| s);
            sculpt::carve(vertices, indices, &sculpt::Laid::new(others)).unwrap_or_else(|| (vertices.to_vec(), indices.to_vec()))
        }
        false => erode(vertices, indices),
    }
}

pub(super) fn split(renderer: &mut Renderer, group: &mut GroupUpload, close: Option<Close>, model: (&[NifSubMesh], usize), level: u8) {
    let Some((start, band)) = reach(level, group.visible_to - group.fade_band) else { return };
    if group.indices.len() > 24_000 || group.indices.is_empty() {
        return;
    }
    let (vertices, indices) = close.unwrap_or_else(|| near(&group.vertices, &group.indices, model, level));
    group.visible_from = start;
    renderer.add_group(GroupUpload {
        vertices,
        indices,
        texture: group.texture.clone(),
        blend: group.blend,
        layer: group.layer,
        two_sided: group.two_sided,
        instances: group.instances.clone(),
        instance_spheres: group.instance_spheres.clone(),
        mobile: group.mobile.clone(),
        particles: None,
        animation: SubMeshAnimation::default(),
        visible_from: 0.,
        visible_to: start + band,
        fade_band: band,
        location: 0,
    });
}

/// Les coutures d'UV dupliquent des sommets. Calculer le relief à partir de
/// positions et de normales soudées, tout en conservant les UV de chaque face.
fn erode(vertices: &[ModelVertex], indices: &[u32]) -> (Vec<ModelVertex>, Vec<u32>) {
    let mut verts = vertices.to_vec();
    let mut tris = indices.to_vec();
    let passes = if indices.len() <= 1200 { 2 } else { 1 };
    for _ in 0..passes {
        let key = |v: Vec3| v.map(|c| if c == 0. { 0 } else { c.to_bits() });
        let mut normals = HashMap::with_capacity(verts.len());
        for v in &verts {
            let sum = normals.entry(key(v.position)).or_insert([0.; 3]);
            for (s, n) in sum.iter_mut().zip(v.normal) {
                *s += n
            }
        }
        // Les arêtes qui partent d'un même sommet prennent la même normale
        // lissée. La seconde passe en refait la somme avec les nouveaux points.
        let smooth: Vec<_> = verts.iter()
            .map(|v| super::camera::vec3_normalize(normals[&key(v.position)]))
            .collect();
        drop(normals);
        let mut mid = HashMap::with_capacity(tris.len() / 2);
        let mut split = |a: u32, b: u32| {
            let pair = (a.min(b), a.max(b));
            *mid.entry(pair).or_insert_with(|| {
                let u = verts[pair.0 as usize];
                let v = verts[pair.1 as usize];
                let mut p: Vec3 = std::array::from_fn(|i| (u.position[i] + v.position[i]) * 0.5);
                let (nu, nv) = (smooth[pair.0 as usize], smooth[pair.1 as usize]);
                let n = super::camera::vec3_normalize(std::array::from_fn(|i| nu[i] + nv[i]));
                let edge: Vec3 = std::array::from_fn(|i| v.position[i] - u.position[i]);
                let len = super::camera::vec3_dot(edge, edge).sqrt();
                // Flèche de l'arc tangent aux extrémités, avec une cassure bornée.
                let curve =
                    super::camera::vec3_dot(edge, std::array::from_fn(|i| nv[i] - nu[i])) * 0.095;
                let noise = (p[0] * 0.26 + p[1] * 0.19 + p[2] * 0.33).sin();
                let limit = (len * 0.10).min(1.7);
                let shift = (curve + noise * limit * 0.54).clamp(-limit, limit);
                for i in 0..3 {
                    p[i] += n[i] * shift
                }
                let id = verts.len() as u32;
                verts.push(ModelVertex {
                    position: p,
                    normal: super::camera::vec3_normalize(std::array::from_fn(|i| {
                        u.normal[i] + v.normal[i]
                    })),
                    uv: std::array::from_fn(|i| (u.uv[i] + v.uv[i]) * 0.5),
                    color: std::array::from_fn(|i| u.color[i].midpoint(v.color[i])),
                });
                id
            })
        };
        let mut next = Vec::with_capacity(tris.len() * 4);
        for t in tris.chunks_exact(3) {
            let (a, b, c) = (t[0], t[1], t[2]);
            let (ab, bc, ca) = (split(a, b), split(b, c), split(c, a));
            next.extend_from_slice(&[a, ab, ca, ab, b, bc, ca, bc, c, ab, bc, ca]);
        }
        tris = next;
    }
    (verts, tris)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::LAND_GRID;

    fn cube(half: f32) -> (Vec<Vec3>, Vec<u32>) {
        let corners = (0..8u32)
            .map(|i| std::array::from_fn(|k| if i >> k & 1 == 1 { half } else { -half }))
            .collect();
        let faces = [[0, 1, 3, 2], [4, 6, 7, 5], [0, 4, 5, 1], [2, 3, 7, 6], [0, 2, 6, 4], [1, 5, 7, 3]];
        let indices = faces.iter().flat_map(|&[a, b, c, d]| [a, b, c, a, c, d]).collect();
        (corners, indices)
    }

    fn flat(height: f32) -> HeightField {
        let mut ground = HeightField::default();
        ground.insert((0, 0), &[[height; LAND_GRID]; LAND_GRID]);
        ground
    }

    #[test]
    fn stone_contacts_keep_the_strongest_shade_even_at_the_edges() {
        let end = SIDE as i32 - 1;
        let points = [(5, 5), (8, 8), (-3, end), (end, -2), (end + 4, end - 3)];
        let mut map = vec![0; SIDE * SIDE];
        for (x, y) in points {
            imprint(&mut map, x, y);
        }
        for (i, &shade) in map.iter().enumerate() {
            let (x, y) = ((i % SIDE) as i32, (i / SIDE) as i32);
            let d2 = points.iter().map(|&(u, v)| (x - u).pow(2) + (y - v).pow(2)).min().unwrap();
            let weight = (1. - d2 as f32 / 27.).max(0.).powi(3);
            assert_eq!(shade, (weight * 255.) as u8, "contact en ({x}, {y})");
        }
    }

    #[test]
    fn grass_contact_follows_the_visible_layer_and_the_turn_of_the_stems() {
        let mut raw = shaders::create_instance_raw([402., 402., 0.], [0.; 3], 1., 0., 0);
        raw.lod_fade = 1.5;
        let bounds = [[-32., -6., 0.], [32., 6., 62.]];
        let mut map = vec![0; SIDE * SIDE];
        let mut lawn = Lawn::default();
        tuft(&mut map, [0.; 2], bounds, &raw, lawn);
        assert!(map.iter().all(|&a| a == 0));
        lawn.level = 1;
        let middle = 100 * SIDE + 100;
        map[middle] = 230; // Une pierre déjà là.
        tuft(&mut map, [0.; 2], bounds, &raw, lawn);
        assert_eq!(map[middle], 230);
        assert!(map[middle + 1] > map[middle + 5] && map[middle + 5] > 0);
        assert_eq!(map[middle + 5 * SIDE], 0);
        let turn = [0., 0., std::f32::consts::FRAC_PI_2];
        let mut rotated = shaders::create_instance_raw([402., 402., 0.], turn, 1., 0., 0);
        rotated.lod_fade = raw.lod_fade;
        map.fill(0);
        tuft(&mut map, [0.; 2], bounds, &rotated, lawn);
        assert!(map[middle + 5 * SIDE] > 0);
        assert_eq!(map[middle + 5], 0);
    }

    #[test]
    fn a_step_of_the_window_does_not_move_or_wrap_the_roots() {
        let mut raw = shaders::create_instance_raw([-511., -83., 0.], [0.; 3], 1., 0., 0);
        raw.lod_fade = 0.5;
        let bounds = [[-20., -20., 0.], [20., 20., 50.]];
        let mut left = vec![0; SIDE * SIDE];
        let mut right = left.clone();
        tuft(&mut left, [-1024., -512.], bounds, &raw, Lawn::default());
        tuft(&mut right, [-512., -512.], bounds, &raw, Lawn::default());
        assert!(right.iter().any(|&a| a > 0));
        for (a, b) in left.chunks_exact(SIDE).zip(right.chunks_exact(SIDE)) {
            assert_eq!(&a[128..], &b[..SIDE - 128]);
            assert_eq!(b[SIDE - 1], 0);
        }
    }

    #[test]
    fn a_half_buried_block_leaves_its_outline_on_the_ground() {
        let ground = flat(100.);
        let (vertices, indices) = cube(40.);
        let raw = shaders::create_instance_raw([1000., 1000., 110.], [0.; 3], 1., 0., 0);
        let (contacts, shards) = trace(&ground, &vertices, &indices, &raw);
        assert!(!contacts.is_empty());
        for &((tx, ty), [x, y]) in &contacts {
            let at = [tx as f32 * TILE + f32::from(x) * 4. + 2., ty as f32 * TILE + f32::from(y) * 4. + 2.];
            let away = at.map(|v| (v - 1000.).abs());
            assert!((away[0].max(away[1]) - 40.).abs() <= 4., "{at:?} n'est pas au pied du bloc");
        }
        // Les éclats reposent sur le sol, autour du bloc.
        assert!(shards.iter().all(|s| s.model_matrix[3][2] == 100.));
        // Sans contact avec le sol, rien.
        let raw = shaders::create_instance_raw([1000., 1000., 400.], [0.; 3], 1., 0., 0);
        assert!(trace(&ground, &vertices, &indices, &raw).0.is_empty());
    }

    #[test]
    fn eroding_keeps_the_mesh_closed_and_close_to_the_original() {
        let (corners, indices) = cube(40.);
        // Chaque face a ses propres sommets, comme aux coutures d'UV d'un vrai rocher.
        let vertices: Vec<ModelVertex> = indices
            .chunks_exact(3)
            .flat_map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| corners[i as usize]);
                let side = |v: Vec3| std::array::from_fn(|k| v[k] - a[k]);
                let normal = super::super::camera::vec3_normalize(
                    super::super::camera::vec3_cross(side(b), side(c)));
                [a, b, c].map(|position| ModelVertex { position, normal, uv: [0.; 2], color: shaders::OPAQUE_WHITE })
            })
            .collect();
        let split: Vec<u32> = (0..vertices.len() as u32).collect();
        let (fine, tris) = erode(&vertices, &split);
        assert_eq!(tris.len(), split.len() * 16);
        // Fermé : chaque arête, reconnue à ses positions, sert à deux triangles.
        let key = |i: u32| fine[i as usize].position.map(f32::to_bits);
        let mut edges = HashMap::new();
        for t in tris.chunks_exact(3) {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (a, b) = (key(a), key(b));
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        assert!(edges.values().all(|&n| n == 2), "l'érosion a ouvert une fente");
        // La marge des sphères de `load_world` est de 3,4 unités.
        assert!(fine.iter().all(|v| v.position.iter().all(|c| c.abs() <= 40. + 3.4)));
    }

    #[test]
    fn a_rock_seam_shares_its_curve_and_keeps_each_sides_uvs() {
        let point = |position, normal, uv| ModelVertex { position, normal, uv, color: shaders::OPAQUE_WHITE };
        let a = |p| point(p, [0., 0., 1.], [0.; 2]);
        let b = |p| point(p, [0., 1., 0.], [1.; 2]);
        let vertices = [
            a([0., 0., 0.]), a([10., 0., 0.]), a([0., 10., 0.]),
            b([10., 0., 0.]), b([-0., 0., 0.]), b([0., 0., 10.]),
        ];
        let (fine, _) = erode(&vertices, &[0, 1, 2, 3, 4, 5]);
        // Milieux des deux copies de la première arête, parcourue en sens inverse.
        assert_eq!(fine[6].position, fine[9].position);
        assert!(fine[6].position[1] > 0. && fine[6].position[2] > 0.);
        assert_eq!((fine[6].uv, fine[9].uv), ([0.; 2], [1.; 2]));
    }

    #[test]
    fn shards_are_closed_and_face_outwards() {
        for shape in 0..SHAPES as u32 {
            let (vertices, indices) = pebble(shape);
            assert_eq!(indices.len(), 60);
            for t in vertices.chunks_exact(3) {
                let middle: Vec3 = std::array::from_fn(|k| t.iter().map(|v| v.position[k]).sum::<f32>() / 3. - if k == 2 { 0.16 } else { 0. });
                assert!(super::super::camera::vec3_dot(middle, t[0].normal) > 0.);
            }
        }
    }

    #[test]
    fn road_rubble_is_known_by_its_picture_alone() {
        let named = |name: &str| is_rubble(&NifMaterial { diffuse: Some(name.into()), ..NifMaterial::default() });
        assert!(named(r"Architecture\Wasteland\ConcreteMetalBase02.dds"));
        assert!(named(r"Architecture\Wasteland\ConcreteMetalBase02.dds|Architecture\Wasteland\ConcreteMetalBase02_N.dds"));
        assert!(!named(r"Architecture\Wasteland\ConcreteMetalBase01.dds|Architecture\Wasteland\ConcreteMetalBase02_N.dds"));
        assert!(!is_rubble(&NifMaterial::default()));
        assert!(include_str!("rocks.wgsl").contains(&format!("const FLAG_RUBBLE: u32 = {RUBBLE}u;")));
        // Rien d'autre ne porte ces deux bits ensemble : une roche n'est pas un bord de sol.
        assert_ne!(ROCK & RUBBLE, RUBBLE);
        assert_ne!(super::super::shaders::MATERIAL_BORDER & RUBBLE, RUBBLE);
    }

    #[test]
    fn only_dry_rock_takes_the_material() {
        let of = |path: &str| is_stone(&NifMaterial { diffuse: Some(path.into()), ..Default::default() });
        assert!(of(r"textures\landscape\nv_rocks\NV_RockFormations_01_D.dds"));
        assert!(of(r"textures\landscape\limestonecliff_d.dds"));
        assert!(!of(r"textures\landscape\RockCanyonRubble01.dds"));
        assert!(!of(r"textures\landscape\nv_rocks\NV_RockFormations_01_Frosted_D.dds"));
        assert!(!of(r"textures\landscape\underwaterrock\WaterRockCanyonNV01.dds"));
        assert!(is_rock(r"meshes\landscape/NV_Rocks\NVN_RockCanyon08.nif"));
        assert!(!is_rock(r"landscape\rocks\cliffs\canyoncavesentrance03cNV.nif"));
    }
}
