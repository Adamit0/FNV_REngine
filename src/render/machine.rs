//! Les machines que le jeu montre en gros plan, animées par leurs propres séquences.
//!
//! Il n'y en a qu'une pour l'instant, et c'est elle qui justifie ce module : le **testeur de
//! VIGUEUR** de Doc Mitchell (`nv_vitomaticvigortester_activate.nif`). Son menu,
//! `love_tester_menu.xml`, ne dessine rien du tout — six zones cliquables d'un pixel et une
//! grande zone invisible. Ce que le joueur voit est ce modèle-là, 229 cartes montées sur des
//! axes, que le moteur fait pivoter pour passer d'une page à l'autre.
//!
//! Chaque carte est rattachée à son nœud comme une peau à un os unique (voir
//! [`nif::Articulated`]), et la machine passe par les emplacements du casting animé : les mêmes
//! tampons réécrits à chaque image que ceux des habitants. Elle est posée **sous** la cellule,
//! loin de tout décor, et c'est la caméra qui vient la regarder : posée devant le joueur, elle
//! se serait enfoncée dans le premier mur venu, celui contre lequel le vrai testeur est adossé.

use std::sync::Arc;

use super::shaders::{self, ModelVertex};
use super::{texture, world, CastPart, Renderer};
use crate::formats::nif::{self, Animation, Articulated, NifTransform, SkinBinding, Skeleton};
use crate::game::animation;
use crate::vfs::VirtualFileSystem;

/// Une pièce de la machine : une forme du fichier, au repos, et ce qu'il faut pour la dessiner.
struct Piece {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    /// Les sommets de repos, dont on ne réécrit que la position et la normale à chaque image.
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
    skin: SkinBinding,
    /// Le nœud qui porte la pièce, par rang de squelette.
    bone: usize,
    texture: Option<String>,
    two_sided: bool,
    alpha_threshold: f32,
    flags: u32,
    /// La texture que le moteur a posée à la place de celle du fichier : un chiffre, un bouton
    /// allumé. Voir [`Machine::set_texture`].
    replaced: Option<String>,
    /// La texture a changé depuis le dernier envoi.
    stale: bool,
}

/// Une machine prête à être montrée. Voir le module.
pub struct Machine {
    pieces: Vec<Piece>,
    pub skeleton: Skeleton,
    /// Nœuds masqués par le fichier lui-même.
    pub hidden: Vec<bool>,
    pub sequences: Vec<Animation>,
    /// Sphère englobante du modèle au repos, dans son propre repère.
    pub bounds: ([f32; 3], f32),
    /// Premier emplacement du casting réservé pour la machine, et la scène pour laquelle il l'a
    /// été : un changement de cellule vide le renderer, et les emplacements avec.
    slots: Option<(usize, u64)>,
    /// Les emplacements sont vidés (machine rangée) : la prochaine image les remplit de nouveau
    /// plutôt que d'en réserver d'autres.
    emptied: bool,
    skinned: Vec<Vec<ModelVertex>>,
    /// Dossier de langue des textures (`french`…), quand le jeu n'est pas en anglais.
    language: Option<String>,
}

impl Machine {
    /// Lit la machine depuis les archives.
    ///
    /// `language` est la valeur de `sLanguage` du jeu. Le modèle cite les textures anglaises
    /// (`textures\terminals\english\vitomatic_page_0.dds`), et c'est le moteur qui les échange
    /// pour celles de la langue installée : les archives françaises livrent les cinq pages et les
    /// deux tableaux de surnoms sous `terminals\french\`.
    pub fn load(vfs: &VirtualFileSystem, path: &str, language: Option<&str>) -> Result<Self, String> {
        let bytes = vfs.read_mesh(path).map_err(|e| format!("{path} : {e}"))?;
        let Articulated { model, skeleton, hidden, sequences } =
            nif::parse_articulated(&bytes).map_err(|e| format!("{path} : {e}"))?;
        let bounds = model.bounding_sphere();
        let pieces: Vec<Piece> = model
            .submeshes
            .into_iter()
            .filter_map(|sub| {
                let skin = sub.skin.clone()?;
                let bone = skeleton.find(skin.bones.first()?)?;
                Some(Piece {
                    vertices: world::build_vertices_swaying(&sub, world::Sway::None),
                    positions: sub.positions,
                    normals: sub.normals,
                    indices: sub.indices,
                    skin,
                    bone,
                    texture: sub.material.diffuse.clone(),
                    two_sided: sub.material.two_sided,
                    // Les chiffres et les boutons sont mélangés (`NiAlphaProperty` sans test) : le
                    // tracé sur un fond transparent, noir une fois l'alpha ignoré. Le casting ne
                    // trie pas ses pièces pour mélanger ; un seuil à mi-hauteur découpe le tracé.
                    alpha_threshold: match (sub.material.alpha_threshold, sub.material.blend) {
                        (Some(threshold), _) => threshold,
                        (None, nif::BlendMode::Opaque) => 0.0,
                        (None, _) => 0.5,
                    },
                    // Sans éclairage : la machine est loin de toute lampe, et le jeu la montre
                    // comme un écran, couleurs franches.
                    flags: world::material_flags(&sub.material) | shaders::MATERIAL_UNLIT,
                    replaced: None,
                    stale: false,
                })
            })
            .collect();
        if pieces.is_empty() {
            return Err(format!("{path} : aucune pièce articulée"));
        }
        let language = language
            .map(str::to_ascii_lowercase)
            .filter(|l| !l.is_empty() && l != "english");
        Ok(Self {
            skinned: vec![Vec::new(); pieces.len()],
            pieces,
            skeleton,
            hidden,
            sequences,
            bounds,
            slots: None,
            emptied: false,
            language,
        })
    }

    /// Rang d'une séquence par son nom.
    pub fn sequence(&self, name: &str) -> Option<usize> {
        self.sequences.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// La pose de repos du fichier, nœud par nœud.
    pub fn rest(&self) -> Vec<NifTransform> {
        self.skeleton.bones.iter().map(|b| b.rest).collect()
    }

    /// Joue une séquence à l'instant `time` sur une pose locale. Voir [`animation::overlay`].
    pub fn play(&self, pose: &mut [NifTransform], sequence: usize, time: f32) {
        if let Some(animation) = self.sequences.get(sequence) {
            animation::overlay(pose, &self.skeleton, animation, time);
        }
    }

    /// Les nœuds affichés : ni masqués par le fichier, ni par `hide`, ni sous un nœud qui l'est.
    pub fn shown(&self, hide: &dyn Fn(&str) -> bool) -> Vec<bool> {
        let mut shown = Vec::with_capacity(self.skeleton.bones.len());
        for (number, bone) in self.skeleton.bones.iter().enumerate() {
            let parent = bone.parent.is_none_or(|p| shown[p]);
            shown.push(parent && !self.hidden[number] && !hide(&bone.name));
        }
        shown
    }

    /// Pose une texture sur les pièces d'un nœud, à la place de celle du fichier.
    ///
    /// C'est ainsi que le moteur d'origine écrit sur la machine : les chiffres des valeurs et
    /// des points restants sont des carrés texturés `BBNumber0.dds`, dont il change l'image
    /// (`BBNumber0` à `BBNumber10`, onze fichiers), et un bouton choisi passe de `BBIncreaseOff`
    /// à `BBIncreaseOn`.
    pub fn set_texture(&mut self, node: &str, path: &str) {
        for piece in &mut self.pieces {
            let name = &self.skeleton.bones[piece.bone].name;
            if name.eq_ignore_ascii_case(node) && piece.replaced.as_deref() != Some(path) {
                piece.replaced = Some(path.to_string());
                piece.stale = true;
            }
        }
    }

    /// Montre la machine dans la pose locale `pose`, posée en `position` avec le lacet `yaw`.
    pub fn show(
        &mut self,
        renderer: &mut Renderer,
        vfs: &VirtualFileSystem,
        pose: &[NifTransform],
        shown: &[bool],
        position: [f32; 3],
        yaw: f32,
    ) {
        let world = self.skeleton.to_world(pose);
        for (number, piece) in self.pieces.iter().enumerate() {
            let out = &mut self.skinned[number];
            out.clear();
            out.extend_from_slice(&piece.vertices);
            if !shown.get(piece.bone).copied().unwrap_or(true) {
                // Une pièce cachée garde son emplacement mais n'a plus d'aire : tous ses sommets
                // sur un même point. Vider l'emplacement coûterait un nouvel envoi des indices
                // chaque fois qu'une page tourne.
                out.iter_mut().for_each(|v| v.position = [0.0; 3]);
                continue;
            }
            let palette = animation::palette(&piece.skin, &self.skeleton, &world);
            animation::deform_each(&piece.positions, &piece.normals, &piece.skin, &palette, |i, p, n| {
                out[i].position = p;
                if !piece.normals.is_empty() {
                    out[i].normal = n;
                }
            });
        }

        let sphere = (position, self.bounds.1 * 2.0 + 1.0);
        let epoch = renderer.scene_epoch();
        match self.slots {
            Some((base, installed)) if installed == epoch && self.emptied => {
                for number in 0..self.pieces.len() {
                    self.fill(renderer, vfs, base + number, number, position, yaw, sphere);
                }
                self.emptied = false;
            }
            Some((base, installed)) if installed == epoch => {
                for number in 0..self.pieces.len() {
                    match self.pieces[number].stale {
                        true => self.fill(renderer, vfs, base + number, number, position, yaw, sphere),
                        false => renderer.reskin_cast(base + number, &self.skinned[number], sphere, None),
                    }
                }
            }
            _ => {
                let base = renderer.add_cast_slots(self.pieces.len());
                for number in 0..self.pieces.len() {
                    self.fill(renderer, vfs, base + number, number, position, yaw, sphere);
                }
                self.slots = Some((base, renderer.scene_epoch()));
                self.emptied = false;
            }
        }
    }

    /// Envoie une pièce entière dans son emplacement : sommets, indices, texture, instance.
    #[allow(clippy::too_many_arguments)]
    fn fill(
        &mut self,
        renderer: &mut Renderer,
        vfs: &VirtualFileSystem,
        slot: usize,
        number: usize,
        position: [f32; 3],
        yaw: f32,
        sphere: ([f32; 3], f32),
    ) {
        let piece = &self.pieces[number];
        let path = piece.replaced.as_deref().or(piece.texture.as_deref());
        let texture = self.texture(renderer, vfs, path);
        let piece = &self.pieces[number];
        let instance =
            shaders::create_instance_raw(position, [0.0, 0.0, yaw], 1.0, piece.alpha_threshold, piece.flags);
        renderer.fill_cast_slot(
            slot,
            Some(CastPart {
                vertices: &self.skinned[number],
                indices: &piece.indices,
                texture,
                two_sided: piece.two_sided,
                instance,
                sphere,
                visible_to: f32::INFINITY,
                fade_band: 1.0,
            }),
        );
        self.pieces[number].stale = false;
    }

    /// Range la machine : ses emplacements restent réservés mais ne dessinent plus rien, et la
    /// machine les reprendra si on la remontre dans la même scène.
    pub fn hide(&mut self, renderer: &mut Renderer) {
        let Some((base, installed)) = self.slots else { return };
        if installed == renderer.scene_epoch() {
            for number in 0..self.pieces.len() {
                renderer.fill_cast_slot(base + number, None);
            }
            self.emptied = true;
        }
    }

    /// Le jeu de textures d'une pièce, dans la langue du jeu quand elle existe.
    fn texture(
        &self,
        renderer: &mut Renderer,
        vfs: &VirtualFileSystem,
        path: Option<&str>,
    ) -> Arc<wgpu::BindGroup> {
        let Some(path) = path else { return renderer.textures.default_bind_group() };
        let localized = self.language.as_ref().and_then(|language| {
            let lower = path.to_ascii_lowercase();
            let at = lower.find("\\english\\")?;
            Some(format!("{}\\{language}\\{}", &path[..at], &path[at + "\\english\\".len()..]))
        });
        let supports_bc = renderer.textures.supports_bc();
        for candidate in localized.iter().map(String::as_str).chain([path]) {
            if let Some(cached) = renderer.textures.get(candidate) {
                return cached;
            }
            let Ok(bytes) = vfs.read_texture(candidate) else { continue };
            let Some(prepared) = texture::prepare(bytes, supports_bc) else { continue };
            return renderer.textures.insert(&renderer.device, &renderer.queue, candidate, prepared);
        }
        renderer.textures.default_bind_group()
    }
}

/// Fige un modèle articulé dans une pose : ses pièces déformées une fois pour toutes, celles
/// des nœuds cachés retirées. Sert à la commande `demo --pose`, pour regarder une machine à
/// un instant précis de ses séquences.
pub fn bake(articulated: &mut Articulated, pose: &[NifTransform], shown: &[bool]) {
    let world = articulated.skeleton.to_world(pose);
    let skeleton = &articulated.skeleton;
    articulated.model.submeshes.retain_mut(|sub| {
        let Some(skin) = sub.skin.take() else { return true };
        if skin.bones.first().and_then(|b| skeleton.find(b)).is_some_and(|b| !shown[b]) {
            return false;
        }
        let palette = animation::palette(&skin, skeleton, &world);
        let (mut positions, mut normals) = (Vec::new(), Vec::new());
        animation::deform(&sub.positions, &sub.normals, &skin, &palette, &mut positions, &mut normals);
        sub.positions = positions;
        sub.normals = normals;
        true
    });
}

#[cfg(test)]
mod tests {
    use crate::formats::nif;
    use crate::vfs::VirtualFileSystem;

    /// Inventaire des pièces du testeur : nœud, texture, étendue des coordonnées de texture.
    #[test]
    #[ignore = "lit l'installation du jeu"]
    fn installed_vigor_tester_pieces() {
        let vfs = VirtualFileSystem::mount(
            "C:/Program Files (x86)/Steam/steamapps/common/Fallout New Vegas/Data",
        )
        .unwrap();
        let bytes = vfs
            .read_mesh("meshes\\architecture\\goodsprings\\nv_vitomaticvigortester_activate.nif")
            .unwrap();
        let art = nif::parse_articulated(&bytes).unwrap();
        for sub in &art.model.submeshes {
            let bone = sub.skin.as_ref().map(|s| s.bones[0].clone()).unwrap_or_default();
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for uv in &sub.uvs {
                for a in 0..2 {
                    lo[a] = lo[a].min(uv[a]);
                    hi[a] = hi[a].max(uv[a]);
                }
            }
            println!(
                "{bone:32} {:60} uv {:.3},{:.3} .. {:.3},{:.3} sommets {}",
                sub.material.diffuse.clone().unwrap_or_default(),
                lo[0], lo[1], hi[0], hi[1], sub.positions.len()
            );
        }
        assert_eq!(art.sequences.len(), 16);
    }
}
