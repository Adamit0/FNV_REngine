//! Ce que la carte graphique s'épargne : la profondeur d'abord, puis le tri de ce qu'elle cache.
//!
//! La lumière d'un pixel coûte cher, et un pixel recouvert la payait pour rien. Quatre temps, tous
//! dans la même image, donc rien n'apparaît en retard quand on tourne la tête ou qu'une porte s'ouvre :
//!
//! 1. la profondeur seule du décor plein ;
//! 2. une pyramide qui en garde le point le plus lointain, pavé par pavé ;
//! 3. le tri : la carte compare la boîte de chaque instance à cette pyramide et ne garde que celles
//!    qui dépassent, dans leur ordre d'origine ;
//! 4. la profondeur des feuillages, puis la lumière, en suites de commandes que la carte lit seule.
//!
//! En 2560 × 1600 sur une RTX 5070 Ti portable, deux mesures alternées avant et après : 19 ms puis
//! 14,5 ms par image en forêt de montagne, 17 puis 14,5 à Primm. Dix vues rendues avec et sans le
//! tri diffèrent d'au plus 2 505 pixels sur quatre millions. Neuf en tout s'écartent de plus de huit
//! niveaux sur 255, aucun de plus de trente-deux.
//!
//! Une carte sans dessin indirect groupé garde la profondeur d'abord et se passe du tri.
use std::cell::OnceCell;
use std::ops::Range;

use super::*;
use super::meshes::Detail;

/// Une commande de dessin, dans la forme que lit la carte.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct Command {
    pub indices: u32,
    pub instances: u32,
    pub first_index: u32,
    pub base_vertex: i32,
    pub first_instance: u32,
}

const COMMAND: u64 = std::mem::size_of::<Command>() as u64;

/// Un paquet d'instances à trier. Voir `Job` dans `cull.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Job {
    center: [f32; 3],
    first: u32,
    half: [f32; 3],
    count: u32,
    command: u32,
    always: u32,
    backwards: u32,
    hold: f32,
}

/// Autant d'instances qu'un groupe de calcul a de voies.
const PACK: u32 = 64;

/// Des commandes qui se suivent et partagent tout ce que le processeur doit lier.
#[derive(Clone, Debug, PartialEq)]
struct Batch {
    pipeline: usize,
    /// Un lot quelconque du paquet : il en donne la texture et les pages.
    group: usize,
    detail: Detail,
    commands: Range<u32>,
}

/// Ce qui distingue deux paquets : le pipeline, la texture si elle compte, les deux pages.
type Key = (usize, usize, (usize, usize));

/// Une commande, le lot qu'elle dessine et la version qu'elle en prend.
type Item = (Key, (usize, Detail), Command);

/// Les dessins d'une image, écrits d'avance.
#[derive(Default)]
struct Plan {
    commands: Vec<Command>,
    jobs: Vec<Job>,
    ahead: Vec<Batch>,
    main: Vec<Batch>,
    /// Les cascades entières, puis les mêmes sans ce que les rayons ombrent.
    shadows: [Vec<Batch>; 2 * shadow::CASCADES],
    loose: Vec<Item>,
}

impl Plan {
    /// La prépasse reprend les premiers paquets de la passe principale.
    /// Dans `plan_place`, tous les feuillages à poser viennent avant le reste.
    fn laid(&self) -> &[Batch] {
        let n = self.main.partition_point(|batch| batch.pipeline >= PIPELINE_COUNT);
        debug_assert!(self.main[..n].iter().all(|batch| batch.pipeline >= PIPELINE_COUNT));
        debug_assert!(self.main[n..].iter().all(|batch| batch.pipeline < PIPELINE_COUNT));
        &self.main[..n]
    }

    fn clear(&mut self) {
        self.commands.clear();
        self.jobs.clear();
        self.ahead.clear();
        self.main.clear();
        self.shadows.iter_mut().for_each(Vec::clear);
    }
}

/// Range à la suite les commandes qui partagent la même clé. Leur ordre est celui de l'itérateur.
fn gather(commands: &mut Vec<Command>, batches: &mut Vec<Batch>, items: impl Iterator<Item = Item>) {
    // Plan::clear a vidé la liste en gardant la mémoire de l'image précédente.
    debug_assert!(batches.is_empty());
    let mut last = None;
    for (key, (group, detail), command) in items {
        let at = commands.len() as u32;
        commands.push(command);
        match batches.last_mut().filter(|_| last == Some(key)) {
            Some(batch) => batch.commands.end = at + 1,
            None => batches.push(Batch { pipeline: key.0, group, detail, commands: at..at + 1 }),
        }
        last = Some(key);
    }
}

pub(super) struct Cull {
    /// La carte lit elle-même des suites de commandes. Sinon le processeur les lui dicte.
    indirect: bool,
    /// Pleins puis découpés, chacun à simple puis à double face.
    ahead: [wgpu::RenderPipeline; 4],
    /// La lumière des découpés, là où leur profondeur est restée. À simple puis à double face.
    laid: [wgpu::RenderPipeline; 2],
    /// Le ciel, là où la profondeur n'a encore rien mis : celui des lieux, puis celui du dehors.
    pub sky: [wgpu::RenderPipeline; 2],
    pyramid_layouts: [wgpu::BindGroupLayout; 2],
    pyramid_pipelines: [wgpu::ComputePipeline; 2],
    sieve_layout: wgpu::BindGroupLayout,
    sieve: wgpu::ComputePipeline,
    frame: wgpu::BindGroup,
    plan: Plan,
    commands: wgpu::Buffer,
    jobs: wgpu::Buffer,
    /// Les instances que le tri a gardées, aux mêmes places que dans le tampon de l'image.
    kept: wgpu::Buffer,
}

/// La profondeur la plus lointaine de chaque pavé de l'image, étage par étage.
pub(super) struct Pyramid {
    size: [u32; 2],
    binds: Vec<wgpu::BindGroup>,
    all: wgpu::TextureView,
    image: wgpu::Buffer,
}

/// Des puissances de deux : chaque étage fait alors exactement la moitié du précédent, et la case
/// d'un pixel s'obtient par simple décalage. Le reste de la texture n'est pas lu.
fn pyramid_size([width, height]: [u32; 2]) -> ([u32; 2], u32) {
    let side = |length: u32| length.div_ceil(2).next_power_of_two();
    let size = [side(width), side(height)];
    // Un rectangle grand comme l'image tient en quatre cases sur quatre bien avant le sommet.
    let levels = (size[0].max(size[1]).ilog2() + 1).saturating_sub(1).max(1);
    (size, levels.min(size[0].min(size[1]).ilog2() + 1))
}

const PYRAMID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

fn shader() -> String {
    let stride = std::mem::size_of::<InstanceRaw>() / 4;
    let flags = std::mem::offset_of!(InstanceRaw, flags) / 4;
    format!(
        "{}const STRIDE: u32 = {stride}u;\nconst FLAGS_WORD: u32 = {flags}u;\nconst FLAG_SWAY: u32 = {}u;\n{}",
        shaders::frame_uniform(),
        shaders::MATERIAL_SWAY,
        include_str!("cull.wgsl"),
    )
}

/// Ce que la carte doit savoir faire pour lire les commandes elle-même.
pub(super) const FEATURES: wgpu::Features = wgpu::Features::INDIRECT_FIRST_INSTANCE;

/// La lumière d'un feuillage dont la profondeur est déjà posée.
pub(super) fn laid_pipeline(
    device: &wgpu::Device, layout: &wgpu::PipelineLayout, model: &wgpu::ShaderModule, two_sided: bool,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Feuillages déjà posés"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: model,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(ModelVertex::desc()), Some(InstanceRaw::desc())],
        },
        fragment: Some(wgpu::FragmentState {
            module: model,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &scene_targets(wgpu::BlendState::REPLACE, true),
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: if two_sided { None } else { Some(wgpu::Face::Back) },
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState { depth_compare: Some(wgpu::CompareFunction::Equal), ..depth_state(false) }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

impl Cull {
    pub fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        textures: &wgpu::BindGroupLayout,
        model_layout: &wgpu::PipelineLayout,
        model: &wgpu::ShaderModule,
        camera: &wgpu::Buffer,
        sky: [wgpu::RenderPipeline; 2],
    ) -> Self {
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Tri par la carte"),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let plain = layout(&[Some(frame_layout)]);
        let textured = layout(&[Some(frame_layout), Some(textures)]);
        let ahead = [(false, false), (true, false), (false, true), (true, true)].map(|(two_sided, cut)| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Profondeur d'abord"),
                layout: Some(if cut { &textured } else { &plain }),
                vertex: wgpu::VertexState {
                    module: model,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(ModelVertex::desc()), Some(InstanceRaw::desc())],
                },
                fragment: cut.then_some(wgpu::FragmentState {
                    module: model,
                    entry_point: Some("fs_ahead"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: if two_sided { None } else { Some(wgpu::Face::Back) },
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    bias: wgpu::DepthBiasState { constant: if cut { 0 } else { AHEAD_BIAS }, slope_scale: 0.0, clamp: 0.0 },
                    ..depth_state(true)
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        });

        let laid = [false, true].map(|two_sided| laid_pipeline(device, model_layout, model, two_sided));

        let compute = wgpu::ShaderStages::COMPUTE;
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: compute, ty, count: None };
        let bindings = |entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("Tri par la carte"), entries })
        };
        let buffer = |ty| wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
        let storage = |read_only| buffer(wgpu::BufferBindingType::Storage { read_only });
        let texture = |sample_type| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let float = texture(wgpu::TextureSampleType::Float { filterable: false });
        let level = wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: PYRAMID_FORMAT,
            view_dimension: wgpu::TextureViewDimension::D2,
        };
        let view_layout = bindings(&[entry(0, buffer(wgpu::BufferBindingType::Uniform))]);
        let pyramid_layouts = [
            bindings(&[entry(0, texture(wgpu::TextureSampleType::Depth)), entry(2, level)]),
            bindings(&[entry(1, float), entry(2, level)]),
        ];
        let sieve_layout = bindings(&[
            entry(3, storage(true)),
            entry(4, storage(true)),
            entry(5, storage(false)),
            entry(6, storage(false)),
            entry(7, float),
            entry(8, buffer(wgpu::BufferBindingType::Uniform)),
        ]);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shader du tri"),
            source: wgpu::ShaderSource::Wgsl(shader().into()),
        });
        let make = |second: &wgpu::BindGroupLayout, entry_point| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry_point),
                layout: Some(&layout(&[Some(&view_layout), Some(second)])),
                module: &module,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let empty = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: 4, usage, mapped_at_creation: false })
        };
        let indirect = device.features().contains(FEATURES);
        Self {
            indirect,
            ahead,
            laid,
            sky,
            pyramid_pipelines: [make(&pyramid_layouts[0], "cs_first"), make(&pyramid_layouts[1], "cs_next")],
            pyramid_layouts,
            sieve: make(&sieve_layout, "cs_sieve"),
            sieve_layout,
            frame: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Tri par la carte"),
                layout: &view_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: camera.as_entire_binding() }],
            }),
            plan: Plan::default(),
            commands: empty("Commandes de dessin", if indirect { COMMANDS } else { wgpu::BufferUsages::COPY_DST }),
            jobs: empty("Paquets à trier", JOBS),
            kept: empty("Instances gardées", KEPT),
        }
    }

    fn pyramid(&self, device: &wgpu::Device, depth: &wgpu::TextureView, image: [u32; 2]) -> Pyramid {
        let (size, levels) = pyramid_size(image);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Pyramide de profondeur"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: PYRAMID_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let views: Vec<wgpu::TextureView> = (0..levels)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let binds = (0..levels as usize)
            .map(|level| {
                let above = if level == 0 { depth } else { &views[level - 1] };
                let first = usize::from(level > 0);
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Étage de la pyramide"),
                    layout: &self.pyramid_layouts[first],
                    entries: &[
                        wgpu::BindGroupEntry { binding: first as u32, resource: wgpu::BindingResource::TextureView(above) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&views[level]) },
                    ],
                })
            })
            .collect();
        let words = [(image[0] as f32).to_bits(), (image[1] as f32).to_bits(), levels, 0];
        Pyramid {
            size: image,
            binds,
            all: texture.create_view(&Default::default()),
            image: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Taille de la pyramide"),
                contents: bytemuck::cast_slice(&words),
                usage: wgpu::BufferUsages::UNIFORM,
            }),
        }
    }

    /// Dessine une suite de commandes, d'un seul appel si la carte sait les lire.
    fn run<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, commands: &Range<u32>) -> u32 {
        if self.indirect {
            pass.multi_draw_indexed_indirect(&self.commands, u64::from(commands.start) * COMMAND, commands.len() as u32);
            return 1;
        }
        for command in &self.plan.commands[commands.start as usize..commands.end as usize] {
            let instances = command.first_instance..command.first_instance + command.instances;
            pass.draw_indexed(command.first_index..command.first_index + command.indices, command.base_vertex, instances);
        }
        commands.len() as u32
    }

    /// Y a-t-il de quoi poser la profondeur d'avance ?
    fn ready(&self) -> bool {
        !self.plan.main.is_empty()
    }
}

const COMMANDS: wgpu::BufferUsages = wgpu::BufferUsages::INDIRECT.union(wgpu::BufferUsages::STORAGE).union(wgpu::BufferUsages::COPY_DST);
const JOBS: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_DST);
const KEPT: wgpu::BufferUsages = wgpu::BufferUsages::VERTEX.union(wgpu::BufferUsages::STORAGE).union(wgpu::BufferUsages::COPY_DST);
pub(super) const INSTANCES: wgpu::BufferUsages = wgpu::BufferUsages::VERTEX.union(wgpu::BufferUsages::STORAGE);

/// Les mêmes triangles, du dernier au premier, sans les retourner. Voir [`Renderer::plan_place`].
pub(super) fn backwards(indices: &[u32]) -> Vec<u32> {
    indices.chunks_exact(3).rev().flatten().copied().collect()
}

/// De combien la profondeur posée d'avance recule, en pas de son format.
///
/// Sans ce recul, une surface échouerait au test strict contre sa propre profondeur. Avec, elle
/// passe, et de deux surfaces confondues la première dessinée l'emporte, comme sans prépasse.
const AHEAD_BIAS: i32 = 4;

/// Ce qu'un feuillage qui remplit la vue peut poser de triangles d'avance. Voir
/// [`Renderer::worth_laying`].
const LEAF_PIXELS: f32 = 1e6;

impl Renderer {
    /// Écrit d'avance les dessins de l'image : les ombres, la profondeur, puis le décor.
    pub(super) fn plan_draws(&mut self) {
        let mut plan = std::mem::take(&mut self.cull.plan);
        plan.clear();
        for (slot, batches) in plan.shadows.iter_mut().enumerate() {
            plan.loose.clear();
            let (slot, apart) = (slot % shadow::CASCADES, slot >= shadow::CASCADES);
            if apart && !self.shadows.apart {
                break;
            }
            for &index in &self.drawn_groups[1 + slot] {
                let group = &self.groups[index];
                if apart && !group.keeps_its_map() {
                    continue;
                }
                let texture = if group.alpha_tested { Arc::as_ptr(&group.texture) as usize } else { 0 };
                for (detail, span) in group.spans(1 + slot, group.ranges[1 + slot].clone()) {
                    let key = (usize::from(group.alpha_tested), texture, group.pages(detail));
                    plan.loose.push((key, (index, detail), group.command(span, detail)));
                }
            }
            // La profondeur gardée est la plus proche, dans quelque ordre qu'on dessine.
            plan.loose.sort_unstable_by_key(|&(key, ..)| key);
            gather(&mut plan.commands, batches, plan.loose.drain(..));
        }
        if self.culling_enabled {
            self.plan_place(&mut plan);
        }
        let write = |buffer: &mut wgpu::Buffer, label: &str, usage, bytes: &[u8]| {
            if !bytes.is_empty() {
                Self::write_growing(&self.device, &self.queue, buffer, label, usage, bytes);
            }
        };
        if self.cull.indirect {
            write(&mut self.cull.commands, "Commandes de dessin", COMMANDS, bytemuck::cast_slice(&plan.commands));
            write(&mut self.cull.jobs, "Paquets à trier", JOBS, bytemuck::cast_slice(&plan.jobs));
            if self.cull.kept.size() < self.instance_buffer.size() {
                self.cull.kept = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Instances gardées"),
                    size: self.instance_buffer.size(),
                    usage: KEPT,
                    mapped_at_creation: false,
                });
            }
        }
        self.cull.plan = plan;
    }

    fn plan_place(&self, plan: &mut Plan) {
        let blank = self.textures.default_bind_group();
        let (mut leaves, mut main) = (Vec::new(), Vec::new());
        plan.loose.clear();
        for &index in &self.drawn_groups[0] {
            let group = &self.groups[index];
            if group.location != self.here || group.layer >= Layer::Water {
                continue;
            }
            // Vitres fermées, le panneau redevient ce que le jeu en a peint. Voir `encode_place`.
            if group.layer == Layer::Opening && (!self.beyond.is_empty() || Arc::ptr_eq(&group.texture, &blank)) {
                continue;
            }
            let range = group.panes.end.max(group.ranges[0].start)..group.ranges[0].end;
            if range.is_empty() {
                continue;
            }
            let texture = Arc::as_ptr(&group.texture) as usize;
            let solid = group.layer == Layer::Solid && group.blend == BlendMode::Opaque && group.particles.is_none();
            let laid = solid && group.leaves.is_some() && self.cull.indirect && self.worth_laying(group, range.clone());
            let ahead = solid && !group.alpha_tested && !self.soil.replaces(group);
            let pipeline = match laid {
                true => PIPELINE_COUNT + usize::from(group.two_sided),
                false => pipeline_index(group.blend, group.two_sided, group.layer.writes_depth()),
            };
            let [low, high] = group.bounds;
            let bounded = group.fabric.is_none() && group.particles.is_none() && low[0] <= high[0];
            let whole = |at: u32| {
                let instance = &self.visible_scratch[at as usize];
                instance.lod_fade == 1.0 && instance.alpha_threshold <= 0.0 && instance.flags & shaders::MATERIAL_BORDER == 0
            };
            // Vu d'assez près pour qu'on pose sa profondeur d'avance, un feuillage se montre entier.
            let close = laid.then(|| (Detail::Backwards, range.clone()));
            let spans = (!laid).then(|| group.spans(0, range)).into_iter().flatten();
            for (detail, span) in close.into_iter().chain(spans) {
                let pages = group.pages(detail);
                if ahead {
                    let mut start = span.start;
                    for at in span.clone() {
                        if at + 1 < span.end && whole(at + 1) == whole(at) {
                            continue;
                        }
                        if whole(at) {
                            plan.loose.push(((usize::from(group.two_sided), 0, pages), (index, detail), group.command(start..at + 1, detail)));
                        }
                        start = at + 1;
                    }
                }
                for first in span.clone().step_by(PACK as usize) {
                    let last = (first + PACK).min(span.end);
                    let item = ((pipeline, texture, pages), (index, detail), group.command(first..last, detail));
                    let job = Job {
                        center: std::array::from_fn(|a| (low[a] + high[a]) * 0.5),
                        first,
                        half: std::array::from_fn(|a| (high[a] - low[a]) * 0.5),
                        count: last - first,
                        command: 0,
                        always: u32::from(!bounded),
                        backwards: u32::from(laid),
                        hold: f32::from(group.grass_hold) / 255.0,
                    };
                    if laid { &mut leaves } else { &mut main }.push((item, job));
                }
            }
        }
        plan.loose.sort_unstable_by_key(|&(key, ..)| key);
        gather(&mut plan.commands, &mut plan.ahead, plan.loose.drain(..));
        // Les feuillages d'abord, du dernier au premier. Leur lumière se pose à profondeur égale, donc
        // le dernier dessiné l'emporte ; ailleurs c'est le premier. Et des feuilles à la même
        // profondeur ne sont pas rares : à 10 000 unités, un pas du tampon en vaut presque une.
        let base = plan.commands.len() as u32;
        for (rank, (_, mut job)) in leaves.iter().rev().chain(&main).copied().enumerate() {
            job.command = base + rank as u32;
            plan.jobs.push(job);
        }
        let items = leaves.into_iter().rev().chain(main).map(|(item, _)| item);
        gather(&mut plan.commands, &mut plan.main, items);
    }

    /// Poser d'abord la profondeur d'un feuillage double ses triangles, et n'en vaut la peine que
    /// s'il couvre assez de pixels.
    fn worth_laying(&self, group: &DrawGroup, range: Range<u32>) -> bool {
        let half = (0..3).map(|a| (group.bounds[1][a] - group.bounds[0][a]).powi(2)).sum::<f32>().sqrt() * 0.5;
        let area: f32 = self.visible_scratch[range.start as usize..range.end as usize]
            .iter()
            .map(|instance| {
                let m = &instance.model_matrix;
                let scale2 = m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[0][2] * m[0][2];
                (half * half * scale2 / distance2([m[3][0], m[3][1], m[3][2]], self.camera.position).max(1.0)).min(1.0)
            })
            .sum();
        area * LEAF_PIXELS > (group.num_indices / 3 * range.len() as u32) as f32
    }

    /// La carte trie-t-elle ? Au-delà de ce qu'une répartition admet, tout se dessine.
    fn sieves(&self) -> bool {
        let most = self.device.limits().max_compute_workgroups_per_dimension as usize;
        self.cull.indirect && (1..=most).contains(&self.cull.plan.jobs.len())
    }

    /// Pose la profondeur du décor plein, en tire la pyramide et trie les instances. Rend `false`
    /// s'il n'y a rien à poser : la passe de scène se débrouille alors comme avant.
    pub(super) fn encode_ahead(&self, encoder: &mut wgpu::CommandEncoder, targets: &Layers, stats: &mut FrameStats) -> bool {
        if !self.cull.ready() {
            return false;
        }
        let mut pass = self.begin_depth(encoder, &targets.depth, wgpu::LoadOp::Clear(1.0));
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        stats.draw_calls += self.draw_batches(&mut pass, &self.cull.plan.ahead, |which| (&self.cull.ahead[which], None));
        drop(pass);

        if self.sieves() {
            let size = targets.water.scene.size();
            let pyramid = targets.pyramid.get_or_init(|| self.cull.pyramid(&self.device, &targets.depth, [size.width, size.height]));
            self.encode_sieve(encoder, pyramid);
        }
        let laid = self.cull.plan.laid();
        if !laid.is_empty() {
            let mut pass = self.begin_depth(encoder, &targets.depth, wgpu::LoadOp::Load);
            pass.set_vertex_buffer(1, self.kept().slice(..));
            stats.draw_calls += self.draw_batches(&mut pass, laid, |which| (&self.cull.ahead[2 + which - PIPELINE_COUNT], Some(1)));
            drop(pass);
        }
        true
    }

    fn begin_depth<'a>(&'a self, encoder: &'a mut wgpu::CommandEncoder, view: &'a wgpu::TextureView, load: wgpu::LoadOp<f32>) -> wgpu::RenderPass<'a> {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Profondeur d'abord"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            occlusion_query_set: None,
            multiview_mask: None,
            timestamp_writes: None,
        });
        pass.set_bind_group(0, &self.camera_bind_group, &[]);
        pass
    }

    /// Le tampon où lire les instances du décor : celui du tri, ou celui de l'image s'il n'a pas lieu.
    fn kept(&self) -> &wgpu::Buffer {
        if self.sieves() { &self.cull.kept } else { &self.instance_buffer }
    }

    fn encode_sieve(&self, encoder: &mut wgpu::CommandEncoder, pyramid: &Pyramid) {
        let cull = &self.cull;
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Tri par la carte"),
            layout: &cull.sieve_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 3, resource: cull.jobs.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: self.instance_buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: cull.kept.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: cull.commands.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&pyramid.all) },
                wgpu::BindGroupEntry { binding: 8, resource: pyramid.image.as_entire_binding() },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("Tri par la carte"), timestamp_writes: None });
        pass.set_bind_group(0, &cull.frame, &[]);
        for (level, bind) in pyramid.binds.iter().enumerate() {
            if level < 2 {
                pass.set_pipeline(&cull.pyramid_pipelines[level]);
            }
            pass.set_bind_group(1, bind, &[]);
            let groups = pyramid.size.map(|length| length.div_ceil(2 << level).div_ceil(8));
            pass.dispatch_workgroups(groups[0], groups[1], 1);
        }
        pass.set_pipeline(&cull.sieve);
        pass.set_bind_group(1, &bind, &[]);
        pass.dispatch_workgroups(cull.plan.jobs.len() as u32, 1, 1);
    }

    /// Le décor plein, les couches du sol et les découpes, dans l'ordre habituel.
    pub(super) fn draw_sieved<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, read: &'a wgpu::BindGroup, stats: &mut FrameStats) {
        pass.set_vertex_buffer(1, self.kept().slice(..));
        // Seule la vue principale trie, et c'est la seule que les rayons connaissent.
        let traced = self.tracer.pipelines();
        let (pipelines, laid) = traced.map_or((&self.pipelines, &self.cull.laid), |(plain, laid, _)| (plain, laid));
        let matter = if traced.is_some() { trace::MATTER_SLOT } else { 1 };
        let pipeline = |which: usize| {
            let laid = which.checked_sub(PIPELINE_COUNT).map(|which| &laid[which]);
            (laid.unwrap_or_else(|| &pipelines[which]), Some(matter))
        };
        if let Some(first) = self.cull.plan.main.first() {
            pass.set_pipeline(pipeline(first.pipeline).0);
            pass.set_bind_group(2, read, &[]);
            if let Some(rays) = self.tracer.bind() {
                pass.set_bind_group(trace::SCENE_SLOT, rays, &[]);
            }
        }
        stats.draw_calls += self.draw_batches(pass, &self.cull.plan.main, pipeline);
        for batch in &self.cull.plan.main {
            let commands = &self.cull.plan.commands[batch.commands.start as usize..batch.commands.end as usize];
            stats.triangles += commands.iter().map(|c| c.indices / 3 * c.instances).sum::<u32>();
        }
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
    }

    /// Les ombres d'une cascade. Les pleins n'ont pas de texture à lier : une carte récente les
    /// reçoit en autant d'appels qu'ils occupent de pages.
    pub(super) fn draw_shadows<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, slot: usize) -> u32 {
        let pipelines = [&self.shadows.opaque, &self.shadows.cutout];
        self.draw_batches(pass, &self.cull.plan.shadows[slot], |which| (pipelines[which], (which == 1).then_some(1)))
    }

    /// `pipeline` donne celui d'un paquet, et la place de la texture s'il la lit.
    fn draw_batches<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        batches: &'a [Batch],
        pipeline: impl Fn(usize) -> (&'a wgpu::RenderPipeline, Option<u32>),
    ) -> u32 {
        let mut bound = meshes::Bound::default();
        let (mut current, mut texture) = (usize::MAX, std::ptr::null());
        let mut calls = 0;
        for batch in batches {
            let group = &self.groups[batch.group];
            let (wanted, textured) = pipeline(batch.pipeline);
            if batch.pipeline != current {
                pass.set_pipeline(wanted);
                current = batch.pipeline;
            }
            if let Some(slot) = textured
                && Arc::as_ptr(&group.texture) != texture
            {
                pass.set_bind_group(slot, group.texture.as_ref(), &[]);
                texture = Arc::as_ptr(&group.texture);
            }
            group.bind(pass, &mut bound, batch.detail);
            calls += self.cull.run(pass, &batch.commands);
        }
        calls
    }
}

/// Une place par jeu de cibles, remplie à la première image qui trie.
pub(super) type Slot = OnceCell<Pyramid>;

#[cfg(test)]
mod tests {
    use super::*;

    /// Les deux shaders passent la validation sans carte graphique, et `Job` mesure ce que Rust envoie.
    #[test]
    fn the_sieve_validates_without_a_card() {
        use wgpu::naga::{TypeInner, front::wgsl, valid};
        for source in [shader(), shaders::model_shader()] {
            let module = wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all()).validate(&module).unwrap();
            if let Some((_, job)) = module.types.iter().find(|(_, t)| t.name.as_deref() == Some("Job")) {
                let TypeInner::Struct { span, .. } = job.inner else { panic!("Job n'est pas une structure") };
                assert_eq!(span as usize, std::mem::size_of::<Job>());
            }
        }
        assert_eq!(COMMAND, 20, "la forme que Vulkan impose");
        assert_eq!(std::mem::size_of::<InstanceRaw>() % 4, 0, "le tri recopie des mots entiers");
    }

    /// Tester les deux expressions WGSL réellement employées par le vent et le tri.
    #[test]
    fn swaying_grass_stays_inside_the_box_seen_by_the_sieve() {
        let Some(gpu) = Gpu::take() else { return };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let progress = offscreen::Progress::track(device);
        let check = r#"
            @group(0) @binding(1) var<storage, read_write> errors: array<u32, 256>;
            @compute @workgroup_size(64) fn check(@builtin(global_invocation_id) id: vec3<u32>) {
                let peak = f32(id.x) / 255.0;
                var bad = 0u;
                for (var k = 0u; k < 64u; k++) {
                    let t = f32(k) * 0.41;
                    let force = array<f32, 6>(0.0, 5.0, 29.0, 80.0, 125.0, 1000.0)[k % 6u];
                    let wind = vec4<f32>(cos(t), sin(t), force, 0.0);
                    let p = vec3<f32>(-71000.0 + 13.0 * f32(id.x), t * 730.0, 8100.0);
                    let margin = wind_margin(peak, force);
                    let bend = wind_sway(p, peak, wind, t);
                    let mid = wind_sway(p, 0.5 * peak, wind, t);
                    bad += u32(any(max(abs(bend), abs(mid)) > margin) || any(margin > vec3<f32>(force + 10.0)));
                }
                // À (250000, 250000), lacet 0,6, la boîte serrée passe de peu derrière
                // la dalle. Le bord du brin passe devant. Ne pas le supprimer sur ce seul test.
                let m = mat4x4<f32>(vec4<f32>(0.0, 0.0, 0.8254017, 0.8253356),
                    vec4<f32>(0.0, 0.0, 0.5646877, 0.5646425), vec4<f32>(0.0),
                    vec4<f32>(0.0, 0.0, -347530.34, -347494.53));
                let top = vec3<f32>(251018.0, 250689.0, 35.0);
                bad += u32(depth_test(m, top, 1198.6, 0.99340373, 0.9934, true));
                bad += u32(depth_test(m, top, 1184.7, 0.99330008, 0.9934, false));
                bad += u32(!depth_test(m, top, 1198.6, 0.99340373, 0.99, true));
                errors[id.x] = bad;
            }
        "#;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None, source: wgpu::ShaderSource::Wgsl(format!("{}{}{}", shader(), shaders::WIND_SWAY, check).into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None, layout: None, module: &module, entry_point: Some("check"), compilation_options: Default::default(), cache: None,
        });
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 256 * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None, layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 1, resource: output.as_entire_binding() }],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(4, 1, 1);
        }
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        wgpu::util::DownloadBuffer::read_buffer(device, queue, &output.slice(..), move |r| { let _ = tx.send(r); });
        let bytes = progress.wait(device, &rx).unwrap().unwrap();
        assert!(bytes.iter().all(|&b| b == 0));
    }

    /// Chaque étage couvre l'image entière, et le dernier assez large pour qu'un rectangle grand
    /// comme elle tienne en quatre cases sur quatre.
    #[test]
    fn the_pyramid_covers_every_pixel() {
        for image in [[2560u32, 1600], [1280, 720], [1707, 1067], [641, 9], [3840, 2160], [16, 16], [5, 3], [1, 1]] {
            let (size, levels) = pyramid_size(image);
            for level in 0..levels {
                for a in 0..2 {
                    let case = (image[a] - 1) >> (level + 1);
                    assert!(case < (size[a] >> level).max(1), "{image:?} étage {level}");
                }
            }
            let most = image[0].max(image[1]) - 1;
            assert!(image[0].min(image[1]) < 512 || most >> levels < 4, "{image:?} : {levels} étages");
        }
    }

    /// L'ordre des triangles s'inverse, pas leur sens : une face visible le reste.
    #[test]
    fn leaves_are_drawn_backwards_without_turning_over() {
        assert_eq!(backwards(&[0, 1, 2, 1, 4, 2]), [1, 4, 2, 0, 1, 2]);
    }

    /// Ne se rejoignent que des commandes voisines de même clé : l'ordre du dessin ne bouge pas.
    #[test]
    fn neighbours_share_a_call_and_the_order_stays() {
        let command = |n| Command { indices: 3, instances: 1, first_index: n, base_vertex: 0, first_instance: n };
        let key = |texture| (0, texture, (1, 1));
        let item = |texture, n| (key(texture), (n as usize, Detail::Whole), command(n));
        let items = [item(1, 0), item(1, 1), item(2, 2), item(1, 3)];
        let mut commands = vec![command(9)];
        let mut batches = Vec::new();
        gather(&mut commands, &mut batches, items.into_iter());
        assert_eq!(batches.iter().map(|b| (b.group, b.commands.clone())).collect::<Vec<_>>(), [(0, 1..3), (2, 3..4), (3, 4..5)]);
        assert_eq!(commands.iter().map(|c| c.first_index).collect::<Vec<_>>(), [9, 0, 1, 2, 3]);
    }

    #[test]
    fn clear_keeps_the_storage_and_forgets_the_previous_leaves() {
        let mut plan = Plan::default();
        let item = |pipeline| {
            let command = Command { indices: 3, instances: 1, first_index: 0, base_vertex: 0, first_instance: 0 };
            ((pipeline, 0, (0, 0)), (0, Detail::Whole), command)
        };
        let items = [item(PIPELINE_COUNT + 1), item(PIPELINE_COUNT), item(PIPELINE_COUNT), item(0)];
        gather(&mut plan.commands, &mut plan.main, items.into_iter());
        assert_eq!(plan.laid(), &plan.main[..2]);
        assert_eq!(plan.laid()[1].commands, 1..3);
        let storage = plan.main.as_ptr();

        plan.clear();
        assert!(plan.laid().is_empty());
        gather(&mut plan.commands, &mut plan.main, std::iter::once(item(0)));
        assert_eq!(plan.main.as_ptr(), storage);
        assert!(plan.laid().is_empty());
        assert_eq!(plan.main[0].commands, 0..1);
    }
}
