//! L'air éclairé : les rayons que coupent un rocher ou une enseigne, les faisceaux de soleil dans
//! une pièce poussiéreuse.
//!
//! La brume du moteur ([`super::shaders`]) dépend de la distance et du regard, jamais des ombres :
//! l'air derrière un immeuble y brille autant qu'en plein soleil. Une passe à demi-résolution suit
//! donc le regard de chaque pixel et n'additionne la lumière que là où elle arrive vraiment.
//!
//! - **Dehors**, vingt pas dans les cascades d'ombre du soleil ou de la lune.
//! - **Dans une pièce**, les mêmes pas dans les faisceaux des fenêtres que mesurent les sondes
//!   ([`super::bounce`]).
//! - **Les lampes** n'ont pas de halo : le jeu en pose beaucoup au milieu du vide, sans ampoule, pour
//!   éclairer une façade ou une salle, et leur halo flottait en boule devant le saloon. Ce sont les
//!   surfaces qui émettent, néons et ampoules, qui débordent d'elles-mêmes ([`super::materials`]).
//!
//! La composition la ramène à la taille de l'image en se tenant du bon côté des arêtes. Elle
//! s'ajoute à la brume et ne voile rien : la météo du jeu garde ses distances.

use super::camera::FrameUniform;
use super::{Renderer, SCENE_FORMAT, shaders};

/// Jusqu'où l'on suit le regard : dehors l'étendue des ombres, dans une pièce celle d'une salle.
const ROOM: f32 = 1600.0;

pub(super) struct Air {
    pub(super) enabled: bool,
    pub(super) layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl Air {
    pub(super) fn new(device: &wgpu::Device, frame: &wgpu::BindGroupLayout, shadows: &wgpu::BindGroupLayout) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Air Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Depth,
                },
                count: None,
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shader air"),
            source: wgpu::ShaderSource::Wgsl(shaders::air_shader().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Air"),
            bind_group_layouts: &[Some(frame), Some(&layout), Some(shadows)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Air"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_air"),
                compilation_options: Default::default(),
                targets: &[Some(SCENE_FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { enabled: true, layout, pipeline }
    }

    /// La cible et son groupe, pour une scène de cette taille.
    pub(super) fn target(&self, device: &wgpu::Device, width: u32, height: u32, depth: &wgpu::TextureView) -> (wgpu::TextureView, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Air"),
            size: wgpu::Extent3d { width: width.div_ceil(2), height: height.div_ceil(2), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Air"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) }],
        });
        (texture.create_view(&wgpu::TextureViewDescriptor::default()), bind)
    }
}

impl Renderer {
    pub fn set_air(&mut self, on: bool) {
        self.air.enabled = on;
    }

    /// L'air a-t-il quelque chose à montrer ? Le portrait d'un menu, lui, n'en a pas : ses lampes
    /// n'appartiennent à aucune référence.
    pub(super) fn air_shows(&self) -> bool {
        self.air.enabled && self.lights.iter().all(|light| light.form != 0)
    }

    pub(super) fn write_air(&self, uniform: &mut FrameUniform) {
        uniform.phase[1] = f32::from(self.air_shows());
        uniform.phase[3] = if self.open_air { uniform.shadow_splits[super::shadow::CLOSE - 1].max(3000.0) } else { ROOM };
    }

    pub(super) fn encode_air(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, bind: &wgpu::BindGroup) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Air"),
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
        pass.set_pipeline(&self.air.pipeline);
        pass.set_bind_group(0, &self.camera_bind_group, &[]);
        pass.set_bind_group(1, bind, &[]);
        pass.set_bind_group(2, &self.shadows.read, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    /// Le shader passe la validation sans carte graphique, et son bloc d'uniformes mesure ce que Rust
    /// envoie : les fenêtres y sont comptées à la main, une de trop décalerait tout.
    #[test]
    fn the_air_shader_validates_without_a_card() {
        use wgpu::naga::{TypeInner, front::wgsl, valid};
        let source = super::shaders::air_shader();
        let module = wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all()).validate(&module).unwrap();
        let frame = module.types.iter().find(|(_, t)| t.name.as_deref() == Some("Frame")).unwrap().1;
        let TypeInner::Struct { span, .. } = frame.inner else { panic!("Frame n'est pas une structure") };
        assert_eq!(span as usize, std::mem::size_of::<super::FrameUniform>());
    }
}
