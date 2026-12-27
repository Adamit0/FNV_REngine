//! La poussière en volume : la carrière de Sloan, la brume des cols du mont Charleston.
//!
//! Le jeu y pose des feuilles de texture qui se croisent. Adoucir leurs bords ne suffisait pas : vue
//! d'en haut ou de près, une feuille reste une image étirée sur un plan. Elles ne sont donc plus
//! dessinées. Au chargement, chacune est répandue dans une petite grille, dont chaque case dit
//! combien de matière le jeu a voulu là. À chaque image, une passe à demi-résolution suit le regard
//! dans cette grille, déchire la matière en volutes que le vent emporte, et compte la lumière qui lui
//! parvient : voir `dust.wgsl`.
//!
//! La composition ramène le résultat à la taille de l'image avec les mêmes poids que l'air éclairé
//! ([`super::air`]).
//!
//! Trois modèles sur les 4 616 surfaces d'effets passent par là : `NVLimestoneDustStorm`, sa variante
//! `HalfViz` et `DLCPittFXMountMist02`, soit 41 exemplaires dans la Mojave. Les deux premiers ont la
//! même géométrie, et partagent leur grille.

use rayon::prelude::*;

use super::camera::FrameUniform;
use super::shaders::{InstanceRaw, ModelVertex};
use super::{GroupUpload, Renderer, SCENE_FORMAT, shaders};
use crate::formats::nif::{BlendMode, NifSubMesh};

/// Nuages traversés par une même image, les plus proches d'abord. Ceux d'Ivanpah se touchent.
pub(super) const CLOUDS: usize = 10;
/// Côté et hauteur d'une grille. À la carrière, 8 200 unités de large : des cases de 128 × 108 × 75.
const SIDE: usize = 64;
pub(super) const HEIGHT: usize = 24;
/// Géométries différentes qu'on sait garder ; au-delà, les nappes restent des nappes.
pub(super) const GRIDS: usize = 12;
/// Côté de la texture de bruit, qui se répète sans couture.
const NOISE: usize = 64;
/// Demi-épaisseur que prend une feuille en se répandant : une part du modèle, jusqu'à tant d'unités.
const SPREAD: (f32, f32) = (0.08, 120.0);

/// Une matière : sa couleur, ce qu'elle arrête de lumière par unité, la taille et la vitesse de ses
/// volutes. Les couleurs sont les moyennes linéaires des textures, pesées par leur opacité.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Matter {
    color: [f32; 3],
    density: f32,
    size: f32,
    speed: f32,
    /// Écrasement des volutes, et largeur de leurs bords : une brume est couchée et floue.
    shape: [f32; 2],
    /// Clarté propre d'une brume de cave, que le jeu dessine sans l'éclairer.
    glow: f32,
}

/// La matière d'une nappe qu'on sait mettre en volume. Celles qui se déplacent restent des nappes :
/// leur grille est figée dans la boîte du modèle.
pub(super) fn matter(sub: &NifSubMesh, inside: bool) -> Option<Matter> {
    if !sub.animation.motion.is_empty() || sub.material.blend != BlendMode::Alpha {
        return None;
    }
    let path = sub.material.diffuse.as_ref()?.to_ascii_lowercase();
    let [low, high] = reach(sub.positions.iter().copied());
    let sides: [f32; 3] = std::array::from_fn(|axis| high[axis] - low[axis]);
    let largest = sides.into_iter().fold(0.0, f32::max);
    // Un filet de fumée est peint sur une seule feuille plate, et c'est son dessin qu'on regarde.
    let flat = sides.into_iter().fold(f32::MAX, f32::min) < 40.0;
    let mut matter = match path.rsplit(['\\', '/']).next()? {
        "fx_limestoneduststorm.dds" => Matter { color: [0.560, 0.491, 0.342], density: 0.0036, size: 340.0, speed: 1.0, shape: [1.35, 0.42], glow: 0.0 },
        "dlcpittsideclouds.dds" => Matter { color: [0.72, 0.73, 0.75], density: 0.0021, size: 400.0, speed: 0.6, shape: [2.4, 0.75], glow: 0.0 },
        // Le sable de Lonesome Road, qui court.
        "duststorm.dds" => Matter { color: [0.30, 0.235, 0.145], density: 0.0030, size: 420.0, speed: 2.2, shape: [1.5, 0.50], glow: 0.0 },
        // Les brumes basses des caves, des grottes et du lac : 542 nappes sous un toit, 116 dehors.
        "smokewispstile.dds" if !flat => Matter { color: [0.62, 0.63, 0.65], density: 0.0014, size: 150.0, speed: 0.30, shape: [2.2, 0.48], glow: if inside { 0.16 } else { 0.0 } },
        // Le nuage de la Sierra Madre, au ras du sol.
        "groundfogscroll.dds" => Matter { color: [0.16, 0.035, 0.025], density: 0.0060, size: 110.0, speed: 0.35, shape: [1.5, 0.60], glow: 0.0 },
        _ => return None,
    };
    // Des volutes plus grandes que la nappe n'y laisseraient qu'une tache.
    if largest < 200.0 {
        return None;
    }
    matter.size = matter.size.min(0.45 * largest);
    Some(matter)
}

/// Les nuages d'un lot de nappes : leur grille, et le passage du modèle à sa boîte.
#[derive(Clone, Copy)]
pub(super) struct Cloud {
    matter: Matter,
    grid: usize,
    bounds: [[f32; 3]; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CloudUniform {
    to_box: [[f32; 4]; 4],
    color: [f32; 4],
    matter: [f32; 4],
    shape: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DustUniform {
    count: [f32; 4],
    clouds: [CloudUniform; CLOUDS],
}

pub(super) struct Dust {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    grid: wgpu::Texture,
    noise: wgpu::Texture,
    samplers: [wgpu::Sampler; 2],
    /// Les grilles déjà faites. Vide aussi longtemps que rien ne demande le bruit.
    grids: Vec<Vec<u8>>,
    /// Ce que voit l'image en cours, avec sa distance.
    seen: Vec<(f32, CloudUniform)>,
    noisy: bool,
}

impl Dust {
    /// La texture du bruit, vide : les fumées la lisent aussi, par le groupe de la caméra.
    pub(super) fn blank_noise(device: &wgpu::Device) -> wgpu::Texture {
        texture(device, "Bruit de poussière", [NOISE; 3], wgpu::TextureFormat::Rg8Unorm)
    }

    /// Remplit le bruit, une fois, quand la scène a de quoi s'en servir.
    pub(super) fn stir(&mut self, queue: &wgpu::Queue) {
        if !std::mem::replace(&mut self.noisy, true) {
            upload(queue, &self.noise, &noise(), [NOISE; 3], 0, 2);
        }
    }

    pub(super) fn new(device: &wgpu::Device, frame: &wgpu::BindGroupLayout, shadows: &wgpu::BindGroupLayout, noise: wgpu::Texture) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
        let read = |view_dimension, sample_type| wgpu::BindingType::Texture { multisampled: false, view_dimension, sample_type };
        let volume = read(wgpu::TextureViewDimension::D3, wgpu::TextureSampleType::Float { filterable: true });
        let filter = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Poussière Layout"),
            entries: &[
                entry(0, read(wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Depth)),
                entry(1, wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                }),
                entry(2, volume),
                entry(3, volume),
                entry(4, filter),
                entry(5, filter),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shader poussière"),
            source: wgpu::ShaderSource::Wgsl(shaders::dust_shader().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Poussière"),
            bind_group_layouts: &[Some(frame), Some(&layout), Some(shadows)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Poussière"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_dust"),
                compilation_options: Default::default(),
                targets: &[Some(SCENE_FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = |address| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Poussière"),
                address_mode_u: address,
                address_mode_v: address,
                address_mode_w: address,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        };
        Self {
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Poussière"),
                size: std::mem::size_of::<DustUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            grid: texture(device, "Grilles de poussière", [SIDE, SIDE, HEIGHT * GRIDS], wgpu::TextureFormat::R8Unorm),
            noise,
            samplers: [sampler(wgpu::AddressMode::ClampToEdge), sampler(wgpu::AddressMode::Repeat)],
            layout,
            pipeline,
            grids: Vec::new(),
            seen: Vec::new(),
            noisy: false,
        }
    }

    /// La cible et son groupe, pour une scène de cette taille.
    pub(super) fn target(&self, device: &wgpu::Device, width: u32, height: u32, depth: &wgpu::TextureView) -> (wgpu::TextureView, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Poussière"),
            size: wgpu::Extent3d { width: width.div_ceil(2), height: height.div_ceil(2), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = |texture: &wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor::default());
        let (grid, noise) = (view(&self.grid), view(&self.noise));
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Poussière"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) },
                wgpu::BindGroupEntry { binding: 1, resource: self.uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&grid) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&noise) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.samplers[0]) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&self.samplers[1]) },
            ],
        });
        (view(&texture), bind)
    }

    /// Le rang de la grille de ces nappes, faite si besoin. `None` quand il n'y a plus de place.
    fn grid(&mut self, queue: &wgpu::Queue, vertices: &[ModelVertex], indices: &[u32]) -> Option<(usize, [[f32; 3]; 2])> {
        let (cells, bounds) = spread(vertices, indices);
        let rank = self.grids.iter().position(|grid| *grid == cells).unwrap_or(self.grids.len());
        if rank == GRIDS {
            return None;
        }
        if rank == self.grids.len() {
            upload(queue, &self.grid, &cells, [SIDE, SIDE, HEIGHT], rank * HEIGHT, 1);
            self.grids.push(cells);
        }
        self.stir(queue);
        Some((rank, bounds))
    }

    pub(super) fn clear(&mut self) {
        self.grids.clear();
        self.seen.clear();
    }

    pub(super) fn unsee(&mut self) {
        self.seen.clear();
    }

    /// Envoie les nuages de l'image, et dit à la composition s'il y en a.
    pub(super) fn write(&mut self, queue: &wgpu::Queue, frame: &wgpu::Buffer) {
        self.seen.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Une cave en a parfois quarante : la dernière montrée s'efface quand une autre va la remplacer.
        if let Some(limit) = self.seen.get(CLOUDS).map(|next| next.0.sqrt()) {
            for (distance, cloud) in &mut self.seen {
                cloud.matter[2] *= ((limit - distance.sqrt()) / (0.25 * limit).max(1.0)).clamp(0.0, 1.0);
            }
        }
        self.seen.truncate(CLOUDS);
        let mut uniform = DustUniform { count: [self.seen.len() as f32, 0.0, 0.0, 0.0], clouds: bytemuck::Zeroable::zeroed() };
        for (to, (_, cloud)) in uniform.clouds.iter_mut().zip(&self.seen) {
            *to = *cloud;
        }
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        let flag = std::mem::offset_of!(FrameUniform, materials) + 4;
        queue.write_buffer(frame, flag as u64, bytemuck::bytes_of(&uniform.count[0]));
    }

    /// Retient un nuage que le tri de l'image vient de trouver dans le champ.
    pub(super) fn see(&mut self, cloud: Cloud, instance: &InstanceRaw, eye: [f32; 3]) {
        let Some(to_box) = to_box(&instance.model_matrix, cloud.bounds) else { return };
        let middle = std::array::from_fn::<f32, 3, _>(|i| (cloud.bounds[0][i] + cloud.bounds[1][i]) * 0.5);
        let middle = super::world::transform_point(&instance.model_matrix, middle);
        let scale = length([instance.model_matrix[0][0], instance.model_matrix[0][1], instance.model_matrix[0][2]]);
        let Matter { color: [r, g, b], density, size, speed, shape: [flat, blur], glow } = cloud.matter;
        // Une version qui s'efface porte une part négative : voir `DrawGroup::lod_fade`.
        let shown = if instance.lod_fade < 0.0 { 1.0 + instance.lod_fade } else { instance.lod_fade };
        self.seen.push((
            super::distance2(middle, eye),
            CloudUniform {
                to_box,
                color: [r, g, b, cloud.grid as f32],
                matter: [density / scale.max(0.01), size, shown.clamp(0.0, 1.0), speed],
                shape: [flat, blur, (0.16 * size).min(55.0), glow],
            },
        ));
    }
}

/// Du monde à la boîte de la grille. `None` pour un exemplaire escamoté, écrasé en un point.
fn to_box(model: &[[f32; 4]; 4], [low, high]: [[f32; 3]; 2]) -> Option<[[f32; 4]; 4]> {
    let [x, y, z] = std::array::from_fn(|i| [model[i][0], model[i][1], model[i][2]]);
    let cross = super::camera::vec3_cross;
    let dot = super::camera::vec3_dot;
    let volume = dot(x, cross(y, z));
    if volume.abs() < 1e-6 {
        return None;
    }
    let at = [model[3][0], model[3][1], model[3][2]];
    let rows = [cross(y, z), cross(z, x), cross(x, y)];
    let mut out = [[0.0, 0.0, 0.0, 1.0]; 4];
    for (i, row) in rows.iter().enumerate() {
        let side = high[i] - low[i];
        for (column, value) in out.iter_mut().zip(row) {
            column[i] = value / (volume * side);
        }
        out[3][i] = (-dot(*row, at) / volume - low[i]) / side;
    }
    for column in &mut out[..3] {
        column[3] = 0.0;
    }
    Some(out)
}

/// Répand les nappes dans une grille : ce que chacune porte d'opacité, étalé de part et d'autre.
fn reach(points: impl Iterator<Item = [f32; 3]>) -> [[f32; 3]; 2] {
    points.fold([[f32::MAX; 3], [f32::MIN; 3]], |[low, high], p| {
        [std::array::from_fn(|i| low[i].min(p[i])), std::array::from_fn(|i| high[i].max(p[i]))]
    })
}

fn spread(vertices: &[ModelVertex], indices: &[u32]) -> (Vec<u8>, [[f32; 3]; 2]) {
    const SIZE: [usize; 3] = [SIDE, SIDE, HEIGHT];
    let [low, high] = reach(vertices.iter().map(|vertex| vertex.position));
    let largest = (0..3).map(|i| high[i] - low[i]).fold(0.0, f32::max);
    let thick = (SPREAD.0 * largest).clamp(1.0, SPREAD.1);
    let (low, high) = (low.map(|v| v - 2.5 * thick), high.map(|v| v + 2.5 * thick));
    let cell: [f32; 3] = std::array::from_fn(|i| (high[i] - low[i]) / SIZE[i] as f32);
    let room = cell[0] * cell[1] * cell[2];
    let mut cells = vec![0.0f32; SIDE * SIDE * HEIGHT];
    for triangle in indices.chunks_exact(3) {
        let corner = |k: usize| &vertices[triangle[k] as usize];
        let [a, b, c] = std::array::from_fn(|k| corner(k).position);
        let alpha: [f32; 3] = std::array::from_fn(|k| f32::from(corner(k).color[3]) / 255.0);
        let side = |p: [f32; 3], q: [f32; 3]| std::array::from_fn::<f32, 3, _>(|i| q[i] - p[i]);
        let (ab, ac) = (side(a, b), side(a, c));
        let area = 0.5 * length(super::camera::vec3_cross(ab, ac));
        // Des points plus serrés que les cases, pour ne pas y laisser de rayures.
        let n = ((length(ab).max(length(ac)).max(length(side(b, c))) / (0.33 * thick)).ceil() as usize).clamp(1, 200);
        let part = area / (n * (n + 1) / 2) as f32 / room;
        for u in 0..n {
            for v in 0..n - u {
                let (s, t) = ((u as f32 + 1.0 / 3.0) / n as f32, (v as f32 + 1.0 / 3.0) / n as f32);
                let at: [usize; 3] = std::array::from_fn(|i| {
                    let p = a[i] + ab[i] * s + ac[i] * t;
                    (((p - low[i]) / cell[i]) as usize).min(SIZE[i] - 1)
                });
                cells[at[0] + SIDE * (at[1] + SIDE * at[2])] += part * (alpha[0] * (1.0 - s - t) + alpha[1] * s + alpha[2] * t);
            }
        }
    }
    // Un flou par axe, répété jusqu'à la même épaisseur en unités quelle que soit la case.
    let pace = [1, SIDE, SIDE * SIDE];
    for axis in 0..3 {
        let turns = (2.0 * (thick / cell[axis]).powi(2)).round().clamp(1.0, 30.0) as usize;
        for _ in 0..turns {
            let from = cells.clone();
            cells.par_iter_mut().enumerate().for_each(|(i, out)| {
                let rank = i / pace[axis] % SIZE[axis];
                let before = if rank > 0 { from[i - pace[axis]] } else { 0.0 };
                let after = if rank + 1 < SIZE[axis] { from[i + pace[axis]] } else { 0.0 };
                *out = 0.25 * before + 0.5 * from[i] + 0.25 * after;
            });
        }
    }
    // Au milieu d'une feuille opaque isolée, le flou laisse 1 / (2,5 × l'épaisseur) de matière.
    let whole = 2.5 * thick * 1.6;
    let cells = cells
        .iter()
        .enumerate()
        .map(|(i, &value)| {
            // Rien au bord : la boîte ne doit pas se voir.
            let edge = (0..3).any(|axis| [0, SIZE[axis] - 1].contains(&(i / pace[axis] % SIZE[axis])));
            if edge { 0 } else { ((1.0 - (-value * whole).exp()) * 255.0).round() as u8 }
        })
        .collect();
    (cells, [low, high])
}

fn texture(device: &wgpu::Device, label: &str, [x, y, z]: [usize; 3], format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: x as u32, height: y as u32, depth_or_array_layers: z as u32 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn upload(queue: &wgpu::Queue, texture: &wgpu::Texture, data: &[u8], [x, y, z]: [usize; 3], from: usize, bytes: usize) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y: 0, z: from as u32 },
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((x * bytes) as u32), rows_per_image: Some(y as u32) },
        wgpu::Extent3d { width: x as u32, height: y as u32, depth_or_array_layers: z as u32 },
    );
}

fn length(v: [f32; 3]) -> f32 {
    super::camera::vec3_dot(v, v).sqrt()
}

fn hash(cell: [i32; 3], period: i32, salt: u32) -> [f32; 3] {
    let [x, y, z] = cell.map(|c| c.rem_euclid(period) as u32);
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ z.wrapping_mul(0xcb1a_b31f) ^ salt.wrapping_mul(0x9e37_79b9);
    std::array::from_fn(|_| {
        h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
        h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
        h ^= h >> 15;
        (h >> 8) as f32 / 16_777_216.0
    })
}

/// Les trois échelles utilisent 4, 8 et 16 cases. Les points voisins
/// réutilisent les mêmes pentes et les mêmes centres, y compris au bord.
fn grains(period: i32, salt: u32) -> impl Fn([i32; 3]) -> [f32; 3] {
    let n = period as usize;
    let table: Vec<_> = (0..period.pow(3))
        .map(|i| hash([i % period, i / period % period, i / period / period], period, salt))
        .collect();
    move |cell| {
        let [x, y, z] = cell.map(|v| {
            if n.is_power_of_two() { v as usize & (n - 1) } else { v.rem_euclid(period) as usize }
        });
        table[x + n * (y + n * z)]
    }
}

/// Les points de la même case partagent les huit pentes de ses sommets.
fn gradient<const N: usize>(points: [[f32; 3]; N], sample: &impl Fn([i32; 3]) -> [f32; 3]) -> [f32; N] {
    let base = points[0].map(f32::floor);
    let f = points.map(|p| std::array::from_fn::<_, 3, _>(|i| p[i] - base[i]));
    let w = f.map(|q| q.map(|t| t * t * t * (t * (t * 6.0 - 15.0) + 10.0)));
    // Comme sum::<f32>(), partir de -0, y compris aux nœuds de la grille.
    let mut out = [-0.0; N];
    for k in 0..8 {
        let step = [k & 1, k >> 1 & 1, k >> 2];
        let slope = sample(std::array::from_fn(|i| base[i] as i32 + step[i]));
        for j in 0..N {
            let near: f32 = (0..3).map(|i| (slope[i] * 2.0 - 1.0) * (f[j][i] - step[i] as f32)).sum();
            out[j] += near * (0..3).map(|i| if step[i] == 1 { w[j][i] } else { 1.0 - w[j][i] }).product::<f32>();
        }
    }
    out
}

/// Des bosses rondes, pleines au milieu de chaque cellule.
fn puffs<const N: usize>(points: [[f32; 3]; N], sample: &impl Fn([i32; 3]) -> [f32; 3]) -> [f32; N] {
    let base = points[0].map(|v| v.floor() as i32);
    let mut best = [f32::MAX; N];
    for k in 0..27 {
        let cell: [i32; 3] = [base[0] + k % 3 - 1, base[1] + k / 3 % 3 - 1, base[2] + k / 9 - 1];
        let seed = sample(cell);
        for j in 0..N {
            let d: f32 = (0..3).map(|i| (cell[i] as f32 + seed[i] - points[j][i]).powi(2)).sum();
            best[j] = best[j].min(d);
        }
    }
    best.map(|d| 1.0 - d.sqrt())
}

/// N points de gauche à droite, dans une seule case à chacune des trois échelles.
fn field<const N: usize>(cells: i32, puff: f32, salt: u32) -> Vec<f32> {
    let slopes = [0, 1, 2].map(|i| grains(cells << i, salt + i));
    let centers = [0, 1, 2].map(|i| grains(cells << i, salt + 3 + i));
    let mut values = vec![0.0; NOISE.pow(3)];
    values.par_chunks_exact_mut(N).enumerate().for_each(|(block, row)| {
        let i = block * N;
        let at = std::array::from_fn::<_, N, _>(|j| [i % NOISE + j, i / NOISE % NOISE, i / NOISE / NOISE]);
        let octave = |k: usize| at.map(|p| p.map(|v| v as f32 / NOISE as f32 * (cells << k) as f32));
        let g = [0, 1, 2].map(|k| gradient(octave(k), &slopes[k]));
        let h = [0, 1, 2].map(|k| puffs(octave(k), &centers[k]));
        for j in 0..N {
            let smooth = g[0][j] + 0.5 * g[1][j] + 0.25 * g[2][j];
            let round = h[0][j] + 0.5 * h[1][j] + 0.25 * h[2][j];
            row[j] = smooth + puff * round;
        }
    });
    values
}

/// x = grandes volutes, y = petites, chacune remise à plat : toutes les valeurs y sont aussi
/// fréquentes, et un seuil se lit donc comme une part de place occupée.
fn noise() -> Vec<u8> {
    let layer = |cells: i32, puff: f32, salt: u32| -> Vec<u8> {
        // Même à l'échelle la plus fine, quatre points de suite tiennent dans
        // une case. Revenir au point par point si les dimensions changent.
        let finest = 4 * cells as usize;
        let values = if NOISE.is_power_of_two() && NOISE.is_multiple_of(4 * finest) {
            field::<4>(cells, puff, salt)
        } else {
            field::<1>(cells, puff, salt)
        };
        let mut order: Vec<u32> = (0..values.len() as u32).collect();
        order.par_sort_unstable_by(|&a, &b| values[a as usize].total_cmp(&values[b as usize]));
        let mut flat = vec![0; values.len()];
        for (rank, &i) in order.iter().enumerate() {
            flat[i as usize] = (rank * 256 / values.len()) as u8;
        }
        flat
    };
    let (large, small) = rayon::join(|| layer(4, 0.45, 1), || layer(4, 0.9, 11));
    large.into_iter().zip(small).flat_map(|(a, b)| [a, b]).collect()
}

impl Renderer {
    /// Ajoute des nappes de poussière : un lot comme un autre pour le tri et les scripts, mais que la
    /// passe de poussière montre à la place du dessin.
    pub(super) fn add_dust(&mut self, upload: GroupUpload, matter: Matter) {
        let before = self.groups.len();
        let grid = self.dust.grid(&self.queue, &upload.vertices, &upload.indices);
        self.add_group(upload);
        if let (Some(group), Some((grid, bounds))) = (self.groups.get_mut(before), grid) {
            group.cloud = Some(Cloud { matter, grid, bounds });
        }
    }

    pub(super) fn dust_shows(&self) -> bool {
        !self.dust.seen.is_empty()
    }

    pub(super) fn encode_dust(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, bind: &wgpu::BindGroup) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Poussière"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            multiview_mask: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.dust.pipeline);
        pass.set_bind_group(0, &self.camera_bind_group, &[]);
        pass.set_bind_group(1, bind, &[]);
        pass.set_bind_group(2, &self.shadows.read, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dust_shader_validates_without_a_card() {
        use wgpu::naga::{TypeInner, front::wgsl, valid};
        let source = shaders::dust_shader();
        let module = wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all()).validate(&module).unwrap();
        for (name, size) in [("Frame", std::mem::size_of::<FrameUniform>()), ("Dust", std::mem::size_of::<DustUniform>())] {
            let found = module.types.iter().find(|(_, t)| t.name.as_deref() == Some(name)).unwrap().1;
            let TypeInner::Struct { span, .. } = found.inner else { panic!("{name} n'est pas une structure") };
            assert_eq!(span as usize, size, "{name}");
        }
    }

    /// Une feuille opaque de 2 000 unités, à mi-hauteur.
    fn sheet() -> (Vec<ModelVertex>, Vec<u32>) {
        let corner = |x, y| ModelVertex { position: [x, y, 500.0], normal: [0.0, 0.0, 1.0], uv: [0.0; 2], color: [255; 4] };
        (vec![corner(0.0, 0.0), corner(2000.0, 0.0), corner(2000.0, 2000.0), corner(0.0, 2000.0)], vec![0, 1, 2, 0, 2, 3])
    }

    #[test]
    fn a_sheet_becomes_a_thick_cloud_that_stops_before_its_box() {
        let (vertices, indices) = sheet();
        let (cells, [low, high]) = spread(&vertices, &indices);
        let at = |p: [f32; 3]| {
            let size = [SIDE, SIDE, HEIGHT];
            let [x, y, z] = std::array::from_fn(|i| ((p[i] - low[i]) / (high[i] - low[i]) * size[i] as f32) as usize);
            cells[x + SIDE * (y + SIDE * z)]
        };
        let heart = at([1000.0, 1000.0, 500.0]);
        assert!((150..=230).contains(&heart), "{heart}");
        // Autant d'un côté que de l'autre, et moins loin de la feuille.
        assert!(at([1000.0, 1000.0, 620.0]) < heart && at([1000.0, 1000.0, 620.0]) > heart / 3);
        assert_eq!(at([low[0] + 1.0, 1000.0, 500.0]), 0);
        // Régulière d'un bout à l'autre : pas de rayures entre les points semés.
        assert!(at([500.0, 700.0, 500.0]).abs_diff(heart) < 12);
    }

    #[test]
    fn a_turned_and_scaled_cloud_keeps_its_box() {
        let model = shaders::create_instance_raw([1000.0, -2000.0, 300.0], [0.3, -0.2, 1.1], 1.7, 0.0, 0).model_matrix;
        let bounds = [[-10.0, -20.0, -30.0], [40.0, 50.0, 60.0]];
        let back = to_box(&model, bounds).unwrap();
        for (corner, expected) in [(bounds[0], 0.0), (bounds[1], 1.0)] {
            let world = super::super::world::transform_point(&model, corner);
            let at = super::super::world::transform_point(&back, world);
            assert!(at.iter().all(|v| (v - expected).abs() < 1e-3), "{at:?}");
        }
        let hidden = [[0.0; 4], [0.0; 4], [0.0; 4], [5.0, 5.0, 5.0, 1.0]];
        assert!(to_box(&hidden, bounds).is_none());
    }

    #[test]
    fn dust_cells_keep_their_seeds_on_both_sides_of_the_seams() {
        for n in [3, 4, 8, 16] {
            let sample = grains(n, 11);
            for x in -1..=n {
                for y in -1..=n {
                    for z in -1..=n {
                        let cell = [x, y, z];
                        assert_eq!(sample(cell), hash(cell, n, 11));
                    }
                }
            }
        }
    }

    #[test]
    fn four_dust_samples_match_the_individual_points() {
        let sample = grains(16, 11);
        for x in 0..16 {
            let row = [0.0, 0.25, 0.5, 0.75].map(|t| [x as f32 + t, 3.5, 15.75]);
            let slopes = gradient(row, &sample);
            let centers = puffs(row, &sample);
            for (j, point) in row.into_iter().enumerate() {
                assert_eq!(slopes[j].to_bits(), gradient([point], &sample)[0].to_bits());
                assert_eq!(centers[j].to_bits(), puffs([point], &sample)[0].to_bits());
            }
        }
    }

    #[test]
    fn the_noise_repeats_and_fills_its_range_evenly() {
        let sample = grains(4, 1);
        let a = [[0.25, 1.5, 3.7]];
        let b = [[4.25, 5.5, -0.3]];
        assert!((gradient(a, &sample)[0] - gradient(b, &sample)[0]).abs() < 1e-4);
        assert!((puffs(a, &sample)[0] - puffs(b, &sample)[0]).abs() < 1e-4);
        let noise = noise();
        assert_eq!(noise.len(), NOISE.pow(3) * 2);
        for channel in 0..2 {
            let below = noise.iter().skip(channel).step_by(2).filter(|&&v| v < 64).count();
            assert_eq!(below, NOISE.pow(3) / 4);
        }
    }
}
