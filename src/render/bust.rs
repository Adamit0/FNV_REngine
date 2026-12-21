//! Le joueur en buste, pour le Reflectron.
//!
//! Le jeu dessine la tête du joueur derrière le `RaceSexMenu`. Ici, elle est assemblée comme celle
//! de n'importe quel habitant — même règle d'habillage ([`world::dress_actor`]), mêmes visages
//! ([`face`]) — sur le record du joueur refait à l'apparence choisie, puis figée dans la première
//! image de l'animation de repos et posée devant la caméra, comme le testeur de VIGUEUR, dans
//! des emplacements du casting.
//!
//! Chaque changement d'apparence donne un nouveau visage (voir [`face::register_player`]) : le
//! buste est alors refait en entier, ce qui coûte la lecture d'une dizaine de maillages et la
//! composition d'une peau de 512 texels de côté, quelques dizaines de millisecondes.

use std::collections::HashSet;
use std::sync::Arc;

use super::shaders::ModelVertex;
use super::world::{self, Rig, HEAD_BONE};
use super::{face, CastPart, Renderer};
use crate::formats::esm::{Actor, EsmContents};
use crate::formats::nif;
use crate::game::animation;
use crate::vfs::VirtualFileSystem;

/// Une forme du buste, déjà en pose.
struct Piece {
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
    texture: Option<String>,
    two_sided: bool,
    alpha_threshold: f32,
    flags: u32,
}

/// Le buste du joueur. Voir le module.
pub struct Bust {
    pieces: Vec<Piece>,
    /// Le milieu de la tête, dans le repère du modèle : ce que la caméra regarde.
    pub head: [f32; 3],
    /// Premier emplacement réservé, combien, et pour quelle scène.
    slots: Option<(usize, usize, u64)>,
    /// Les pièces ont changé depuis le dernier envoi.
    stale: bool,
}

/// Combien d'emplacements réserver : un buste en compte une dizaine (torse, mains, crâne, deux
/// yeux, sourcils, barbe, coiffure en deux formes), une barbe mixte deux de plus.
const SLOTS: usize = 16;

impl Bust {
    pub fn new() -> Self {
        Self { pieces: Vec::new(), head: [0.0, 0.0, 120.0], slots: None, stale: true }
    }

    /// Refait le buste pour `actor`, dont le visage est rangé sous `owner`.
    pub fn rebuild(&mut self, vfs: &VirtualFileSystem, contents: &EsmContents, rig: &Rig, actor: &Actor, owner: u32) {
        let mut on_head = HashSet::new();
        // Sans rien de ce qu'il porte : l'inventaire du joueur commence par le Pip-Boy, dont les
        // trente morceaux du bras gauche n'ont rien à faire dans un miroir. Reste la peau de sa
        // race — le torse, les mains — et tout ce qui fait son visage.
        let mut bare = actor.clone();
        bare.inventory.clear();
        let dressed = world::dress_actor(contents, &bare, owner, &mut on_head);
        let time = rig.idle.start;
        let mut pieces = Vec::new();
        // Le corps et les mains du miroir partagent la teinte du visage, comme ceux des PNJ.
        let tints = face::SkinTints::new(dressed.models.iter().map(String::as_str));
        for key in &dressed.models {
            let mut model = match face::read_model(vfs, contents, key, &tints) {
                Ok(model) => model,
                Err(e) => {
                    eprintln!("[Reflectron] Pièce illisible ({e}) : {key}");
                    continue;
                }
            };
            match on_head.contains(key) {
                true => rig.attach(&mut model, HEAD_BONE, time),
                false => rig.pose(&mut model, time, true),
            };
            for sub in &model.submeshes {
                if sub.dismember_cap || sub.indices.is_empty() {
                    continue;
                }
                pieces.push(Piece {
                    vertices: world::build_vertices_swaying(sub, world::Sway::None),
                    indices: sub.indices.clone(),
                    texture: sub.material.diffuse.clone(),
                    two_sided: sub.material.two_sided,
                    alpha_threshold: match (sub.material.alpha_threshold, sub.material.blend) {
                        (Some(threshold), _) => threshold,
                        (None, nif::BlendMode::Opaque) => 0.0,
                        // Les cheveux et les cils sont mélangés ; le casting ne trie pas ses
                        // pièces, un seuil découpe les mèches.
                        (None, _) => 0.5,
                    },
                    flags: world::material_flags(&sub.material),
                });
            }
        }
        pieces.truncate(SLOTS - 1);
        pieces.push(backdrop());
        let world = rig.skeleton.to_world(&animation::local_pose(&rig.skeleton, &rig.idle, time));
        if let Some(head) = rig.skeleton.find(HEAD_BONE).and_then(|bone| world.get(bone)) {
            self.head = head.translation;
        }
        println!(
            "[Reflectron] Tête refaite : {} pièce(s) de {} modèle(s), tête en ({:.0}, {:.0}, {:.0}).",
            pieces.len(),
            dressed.models.len(),
            self.head[0],
            self.head[1],
            self.head[2]
        );
        self.pieces = pieces;
        self.stale = true;
    }

    /// Montre le buste posé en `position`, tourné de `yaw` degrés.
    pub fn show(
        &mut self,
        renderer: &mut Renderer,
        vfs: &VirtualFileSystem,
        contents: &EsmContents,
        position: [f32; 3],
        yaw: f32,
    ) {
        let epoch = renderer.scene_epoch();
        let base = match self.slots {
            Some((base, _, installed)) if installed == epoch => base,
            _ => {
                let base = renderer.add_cast_slots(SLOTS);
                self.slots = Some((base, SLOTS, renderer.scene_epoch()));
                self.stale = true;
                base
            }
        };
        if !self.stale {
            for number in 0..self.pieces.len().min(SLOTS) {
                renderer.cast_skin(base + number, renderer.player_skin);
            }
            return;
        }
        let sphere = (position, 200.0);
        for number in 0..SLOTS {
            let Some(piece) = self.pieces.get(number) else {
                renderer.fill_cast_slot(base + number, None);
                continue;
            };
            let texture = texture(renderer, vfs, contents, piece.texture.as_deref());
            let mut instance = super::shaders::create_instance_raw(
                position,
                [0.0, 0.0, yaw.to_radians()],
                1.0,
                piece.alpha_threshold,
                piece.flags,
            );
            renderer.player_skin.apply(&mut instance);
            renderer.fill_cast_slot(
                base + number,
                Some(CastPart {
                    vertices: &piece.vertices,
                    indices: &piece.indices,
                    texture,
                    two_sided: piece.two_sided,
                    instance,
                    sphere,
                    visible_to: f32::INFINITY,
                    fade_band: 1.0,
                }),
            );
        }
        self.stale = false;
    }

    /// Range le buste : ses emplacements ne dessinent plus rien.
    pub fn hide(&mut self, renderer: &mut Renderer) {
        let Some((base, count, installed)) = self.slots else { return };
        if installed == renderer.scene_epoch() {
            for number in 0..count {
                renderer.fill_cast_slot(base + number, None);
            }
        }
        self.stale = true;
    }
}

impl Default for Bust {
    fn default() -> Self {
        Self::new()
    }
}

/// Le fond derrière la tête : le jeu la dessine sur du noir, à part du monde. Un panneau noir,
/// sans éclairage, à 150 unités derrière elle, assez grand pour remplir le champ de la caméra
/// du Reflectron, cache le ciel qu'on verrait sinon sous le sol de la cellule.
fn backdrop() -> Piece {
    const BEHIND: f32 = -150.0;
    const SIDE: f32 = 300.0;
    let corner = |x: f32, z: f32| ModelVertex {
        position: [x, BEHIND, z],
        normal: [0.0, 1.0, 0.0],
        // Même la texture blanche est filtrée. Avec des UV constants, le filtrage anisotrope
        // peut noircir le portrait entier sous Vulkan (lavapipe).
        uv: [(x + SIDE) / (2.0 * SIDE), (z + SIDE) / (3.0 * SIDE)],
        color: [0, 0, 0, 255],
    };
    Piece {
        vertices: vec![corner(-SIDE, -SIDE), corner(SIDE, -SIDE), corner(SIDE, 2.0 * SIDE), corner(-SIDE, 2.0 * SIDE)],
        indices: vec![0, 1, 2, 0, 2, 3],
        texture: None,
        two_sided: true,
        alpha_threshold: 0.0,
        flags: super::shaders::MATERIAL_UNLIT,
    }
}

#[test]
fn backdrop_has_non_degenerate_texture_coordinates() {
    let panel = backdrop();
    for triangle in panel.indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|i| panel.vertices[i as usize].uv);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        assert!(area.abs() > f32::EPSILON);
    }
}

/// La texture d'une pièce : un fichier, ou la peau composée du visage.
pub(super) fn texture(renderer: &mut Renderer, vfs: &VirtualFileSystem, contents: &EsmContents, path: Option<&str>) -> Arc<wgpu::BindGroup> {
    let Some(path) = path else { return renderer.textures.default_bind_group() };
    if let Some(cached) = renderer.textures.get(path) {
        return cached;
    }
    let supports_bc = renderer.textures.supports_bc();
    match face::read_texture(vfs, contents, path, supports_bc) {
        Some(prepared) => renderer.textures.insert(&renderer.device, &renderer.queue, path, prepared),
        None => renderer.textures.default_bind_group(),
    }
}
