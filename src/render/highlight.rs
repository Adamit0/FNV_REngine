//! Le membre choisi dans le V.A.T.S. On redessine seulement sa surface
//! visible dans la teinte du HUD, sans jamais écrire dans le maillage ni
//! le matériau du personnage. Sortir du menu suffit à retrouver la pose.

use super::{DrawGroup, FrameStats, InstanceRaw, ModelVertex, Renderer, depth_state, scene_targets, ui::Color, world::Hold};
use crate::formats::{esm::vats::Part, nif::Skeleton};
use wgpu::util::DeviceExt;

pub(super) struct Limb<'a> {
    skeleton: &'a Skeleton,
    selected: Vec<bool>,
}

impl<'a> Limb<'a> {
    pub(super) fn new(skeleton: &'a Skeleton, parts: &[Part], kind: u8) -> Self {
        // Chaque racine de membre interrompt l'héritage du parent. Ainsi le
        // tronc s'arrête aux épaules même si un bras est caché derrière un mur.
        let mut roots = vec![None; skeleton.bones.len()];
        for part in parts {
            let root = if part.root.is_empty() { None } else { skeleton.find(&part.root) };
            if let Some(i) = root.or_else(|| skeleton.find(&part.bone)) {
                roots[i] = Some(part.kind);
            }
        }
        for (i, bone) in skeleton.bones.iter().enumerate() {
            if roots[i].is_none() {
                roots[i] = bone.parent.and_then(|parent| roots.get(parent).copied().flatten());
            }
        }
        Self { skeleton, selected: roots.iter().map(|&id| id == Some(kind)).collect() }
    }

    fn contains(&self, i: usize) -> bool {
        self.selected.get(i).copied().unwrap_or(false)
    }
}

#[derive(Default)]
pub(super) struct Mask {
    colors: Vec<[u8; 4]>,
    slots: Vec<(usize, u64)>,
}

impl Mask {
    pub(super) fn add(&mut self, slot: usize, len: usize, hold: &Hold, limb: &Limb, color: Color) {
        let [r, g, b] = [color.r, color.g, color.b].map(|v| (v * 255.).round() as u8);
        let start = self.colors.len();
        let end = start + len;
        match hold {
            Hold::Skin(skin) => {
                let palette: Vec<_> =
                    skin.bones.iter().map(|b| limb.skeleton.find(b).is_some_and(|i| limb.contains(i))).collect();
                if !palette.contains(&true) {
                    return;
                }
                for (indices, weights) in skin.bone_of.iter().zip(&skin.weight_of).take(len) {
                    let weight = indices
                        .iter()
                        .zip(weights)
                        .filter(|(i, _)| palette.get(**i as usize) == Some(&true))
                        .map(|(_, w)| w)
                        .sum::<f32>();
                    self.colors.push([r, g, b, (weight * 255.).round() as u8]);
                }
                self.colors.resize(end, [r, g, b, 0]);
            }
            Hold::Bone(i) if limb.contains(*i) => self.colors.resize(end, [r, g, b, 255]),
            _ => return,
        }
        if self.colors[start..].iter().any(|v| v[3] > 0) {
            self.slots.push((slot, start as u64 * 4));
        } else {
            self.colors.truncate(start);
        }
    }
}

pub(super) struct Highlight {
    pipeline: wgpu::RenderPipeline,
    selection: Option<(u32, u8)>,
    colors: Option<wgpu::Buffer>,
    groups: Vec<(usize, u64)>,
}

impl Renderer {
    pub fn change_limb(&mut self, choice: Option<(u32, u8)>) -> bool {
        if choice == self.highlight.selection {
            return false;
        }
        self.highlight.selection = choice;
        self.highlight.colors = None;
        self.highlight.groups.clear();
        true
    }

    pub(super) fn mark_limb(&mut self, mask: Mask) {
        if mask.slots.is_empty() {
            return;
        }
        self.highlight.groups =
            mask.slots.iter().filter_map(|&(slot, offset)| Some((*self.cast.get(slot)? as usize, offset))).collect();
        self.highlight.colors = Some(self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Membre visé"),
            contents: bytemuck::cast_slice(&mask.colors),
            usage: wgpu::BufferUsages::VERTEX,
        }));
    }
}

impl Highlight {
    pub(super) fn new(device: &wgpu::Device, shader: &wgpu::ShaderModule, camera: &wgpu::BindGroupLayout) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Visée"),
            bind_group_layouts: &[Some(camera)],
            immediate_size: 0,
        });
        // Seule la face qui a déjà écrit sa profondeur reçoit la surimpression.
        // Un vêtement, un poteau ou une autre cible la cachent normalement.
        let depth = wgpu::DepthStencilState { depth_compare: Some(wgpu::CompareFunction::Equal), ..depth_state(false) };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Visée"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_limb"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(ModelVertex::desc()),
                    Some(InstanceRaw::desc()),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: 4,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![15 => Unorm8x4],
                    }),
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_limb"),
                compilation_options: Default::default(),
                targets: &scene_targets(wgpu::BlendState::ALPHA_BLENDING, false),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(depth),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, selection: None, colors: None, groups: Vec::new() }
    }

    pub(super) fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        frame: &'a wgpu::BindGroup,
        groups: &'a [DrawGroup],
        stats: &mut FrameStats,
    ) {
        let Some(buffer) = &self.colors else { return };
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, frame, &[]);
        for &(index, offset) in &self.groups {
            let Some(group) = groups.get(index) else { continue };
            let range = group.ranges[0].clone();
            if range.is_empty() {
                continue;
            }
            pass.set_vertex_buffer(0, group.vertex_buffer.slice());
            pass.set_vertex_buffer(2, buffer.slice(offset..));
            // La même version que l'image : le contour se pose à profondeur égale.
            for (detail, span) in group.spans(0, range) {
                let (indices, count) = group.indices(detail);
                pass.set_index_buffer(indices.slice(), wgpu::IndexFormat::Uint32);
                stats.draw_calls += 1;
                stats.triangles += (count / 3) * span.len() as u32;
                pass.draw_indexed(0..count, 0, span);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::nif::{Bone, NifTransform, SkinBinding};

    #[test]
    fn roots_split_the_body_and_weights_follow_the_joint() {
        let bone = |name: &str, parent| Bone { name: name.into(), parent, rest: NifTransform::identity() };
        let skeleton = Skeleton {
            bones: vec![
                bone("Tronc", None),
                bone("", Some(0)),
                bone("Tête", Some(1)),
                bone("Bras", Some(0)),
                bone("Main", Some(3)),
            ],
        };
        let part = |kind, root: &str, aim: &str| Part {
            name: String::new(),
            bone: aim.into(),
            root: root.into(),
            kind,
            value: 0,
            health: 0,
            chance: 0,
            absolute: false,
            ..Default::default()
        };
        let parts = [part(0, "", "Tronc"), part(1, "Inconnu", "Tête"), part(3, "Bras", "Main")];
        let arm = Limb::new(&skeleton, &parts, 3);
        assert_eq!(arm.selected, [false, false, false, true, true]);
        let chest = Limb::new(&skeleton, &parts, 0);
        assert_eq!(chest.selected, [true, true, false, false, false]);
        let skin = Hold::Skin(SkinBinding {
            bones: vec!["TRONC".into(), "Bras".into(), "Main".into()],
            bone_of: vec![[0, 1, 2, 3], [0, 1, 2, 3]],
            weight_of: vec![[0.25, 0.5, 0.25, 0.], [1., 0., 0., 0.]],
            ..Default::default()
        });
        let mut mask = Mask::default();
        let color = Color::rgb8(55, 255, 90);
        mask.add(2, 3, &skin, &arm, color);
        mask.add(3, 1, &Hold::Bone(4), &arm, color);
        mask.add(4, 1, &Hold::Rigid(4), &arm, color);
        mask.add(5, 1, &Hold::Bone(1), &arm, color);
        assert_eq!(mask.slots, [(2, 0), (3, 12)]);
        assert_eq!(mask.colors, [[55, 255, 90, 191], [55, 255, 90, 0], [55, 255, 90, 0], [55, 255, 90, 255]]);
    }
}
