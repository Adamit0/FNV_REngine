//! La lumière indirecte par rayons : une passe à demi-taille, sa mémoire et son flou.
//!
//! Les sondes de [`super::bounce`] mesurent la lumière tous les 80 à 128 unités. Elles savent qu'une
//! ruelle est sombre, pas que le dessous d'une table l'est. Ici chaque pixel lance un rayon au hasard
//! dans l'hémisphère qu'il voit ; ce que ce rayon touche renvoie la lumière selon la même règle que les
//! sondes, et celles-ci fournissent les rebonds suivants. Le ton d'ensemble reste donc celui du jeu.
//!
//! Un rayon par pixel n'est que du bruit. Trois choses le rendent lisible : l'accumulation d'une image à
//! l'autre, un flou qui s'arrête aux arêtes, et le choix de ce qu'on accumule — le **rapport** entre ce
//! que les rayons trouvent et ce que les sondes annonçaient, qui ne connaît ni texture ni couleur de mur.

use std::cell::Cell;

use super::{Renderer, SCENE_FORMAT, shaders};

const PLACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;

pub(super) struct Gatherer {
    layout: wgpu::BindGroupLayout,
    gather: wgpu::RenderPipeline,
    remember: wgpu::RenderPipeline,
    blur: [wgpu::RenderPipeline; 3],
    sampler: wgpu::Sampler,
}

/// Les cibles d'une résolution donnée.
pub(super) struct Gathered {
    raw: wgpu::TextureView,
    raw_bind: wgpu::BindGroup,
    kept: [[wgpu::TextureView; 2]; 2],
    kept_binds: [wgpu::BindGroup; 2],
    smooth: [wgpu::TextureView; 2],
    /// Selon l'historique qui vient d'être écrit : les trois flous à la suite.
    smooth_binds: [[wgpu::BindGroup; 3]; 2],
    turn: Cell<usize>,
}

impl Gatherer {
    pub fn new(device: &wgpu::Device, frame: &wgpu::BindGroupLayout, rays: &wgpu::BindGroupLayout) -> Self {
        let read = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let color = wgpu::TextureSampleType::Float { filterable: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Lumière indirecte"),
            entries: &[
                read(0, wgpu::TextureSampleType::Depth),
                read(1, color),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                read(3, color),
                read(4, color),
                read(5, color),
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shader lumière indirecte"),
            source: wgpu::ShaderSource::Wgsl(shaders::gather_shader().into()),
        });
        // Seule la première passe traverse la scène. La lier aux autres la ferait revalider en entier.
        let [traced, plain] = [&[Some(frame), Some(&layout), None, None, Some(rays)][..], &[Some(frame), Some(&layout)]].map(|groups| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Lumière indirecte"),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        });
        let build = |entry: &'static str, formats: &[wgpu::TextureFormat]| {
            let targets: Vec<_> = formats.iter().map(|&format| Some(wgpu::ColorTargetState::from(format))).collect();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(if entry == "fs_gather" { &traced } else { &plain }),
                vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            gather: build("fs_gather", &[SCENE_FORMAT]),
            remember: build("fs_remember", &[SCENE_FORMAT, PLACE_FORMAT]),
            blur: ["fs_blur1", "fs_blur2", "fs_blur4"].map(|entry| build(entry, &[SCENE_FORMAT])),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Sondes"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            layout,
        }
    }

    pub fn targets(&self, device: &wgpu::Device, width: u32, height: u32, depth: &wgpu::TextureView, surface: &wgpu::TextureView) -> Gathered {
        let size = wgpu::Extent3d { width: width.div_ceil(2), height: height.div_ceil(2), depth_or_array_layers: 1 };
        let make = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let raw = make("Rayons du moment", SCENE_FORMAT);
        let kept: [[_; 2]; 2] = std::array::from_fn(|_| [make("Lumière retenue", SCENE_FORMAT), make("Lieu retenu", PLACE_FORMAT)]);
        let smooth = [make("Lumière lissée A", SCENE_FORMAT), make("Lumière lissée B", SCENE_FORMAT)];
        let bind = |light: &wgpu::TextureView, past: &wgpu::TextureView, place: &wgpu::TextureView| {
            let view = |binding, view| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) };
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Lumière indirecte"),
                layout: &self.layout,
                entries: &[
                    view(0, depth),
                    view(1, surface),
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    view(3, light),
                    view(4, past),
                    view(5, place),
                ],
            })
        };
        Gathered {
            // La première passe n'en lit que la profondeur et les surfaces.
            raw_bind: bind(&smooth[0], &smooth[0], &kept[0][1]),
            kept_binds: [1, 0].map(|other: usize| bind(&raw, &kept[other][0], &kept[other][1])),
            smooth_binds: [0, 1].map(|turn: usize| {
                let place = &kept[turn][1];
                [bind(&kept[turn][0], &raw, place), bind(&smooth[0], &raw, place), bind(&smooth[1], &raw, place)]
            }),
            raw,
            kept,
            smooth,
            turn: Cell::new(0),
        }
    }
}

impl Gathered {
    /// Ce que la composition lit : la lumière lissée, et le lieu de chacun de ses pixels.
    pub fn views(&self, turn: usize) -> [&wgpu::TextureView; 2] {
        [&self.smooth[0], &self.kept[turn][1]]
    }

    /// L'historique que la dernière passe a écrit.
    pub fn last(&self) -> usize {
        1 - self.turn.get()
    }
}

impl Renderer {
    /// Lance les rayons, les ajoute à ce qu'on savait, et lisse le tout.
    pub(super) fn encode_gathering(&self, encoder: &mut wgpu::CommandEncoder, gathered: &Gathered) -> u32 {
        let (Some(gatherer), Some(rays)) = (&self.gatherer, self.tracer.bind()) else { return 0 };
        let turn = gathered.turn.get();
        gathered.turn.set(1 - turn);
        let [kept, place] = &gathered.kept[turn];
        let steps: [(&str, &wgpu::RenderPipeline, &wgpu::BindGroup, &[&wgpu::TextureView]); 5] = [
            ("Rayons indirects", &gatherer.gather, &gathered.raw_bind, &[&gathered.raw]),
            ("Mémoire de la lumière", &gatherer.remember, &gathered.kept_binds[turn], &[kept, place]),
            ("Lissage 1", &gatherer.blur[0], &gathered.smooth_binds[turn][0], &[&gathered.smooth[0]]),
            ("Lissage 2", &gatherer.blur[1], &gathered.smooth_binds[turn][1], &[&gathered.smooth[1]]),
            ("Lissage 4", &gatherer.blur[2], &gathered.smooth_binds[turn][2], &[&gathered.smooth[0]]),
        ];
        for (step, (label, pipeline, bind, views)) in steps.into_iter().enumerate() {
            let attachments: Vec<_> = views
                .iter()
                .map(|view| {
                    Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })
                })
                .collect();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                multiview_mask: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            pass.set_bind_group(1, bind, &[]);
            if step == 0 {
                pass.set_bind_group(4, rays, &[]);
            }
            pass.draw(0..3, 0..1);
        }
        5
    }
}

pub(super) fn shader() -> String {
    format!(
        "const GENEROUS: f32 = {:?};\nconst EVERYWHERE: f32 = {:?};\nconst INDOORS: f32 = {:?};\n\
         const GATHER_REACH: f32 = 6000.0;\nconst GATHER_MEMORY: f32 = 40.0;\n{}",
        super::bounce::GENEROUS,
        super::bounce::EVERYWHERE,
        super::bounce::INDOORS,
        include_str!("gather.wgsl"),
    )
}
