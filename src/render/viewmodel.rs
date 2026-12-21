//! Les bras du joueur et son arme, en vue subjective.
//!
//! Le jeu ne dessine pas le corps entier sous la caméra : il a pour cela un second squelette
//! (`_1stperson\skeleton.nif`), réduit au buste et aux bras, avec un os `Camera1st` qui marque
//! l'œil, et ses propres séquences — viser, dégainer, rengainer, tirer, recharger — rangées dans
//! le même dossier sous les mêmes noms que celles du corps entier. On y habille le joueur comme
//! [`Avatar`](super::avatar::Avatar) le fait, à deux différences près : la tête n'est pas montrée,
//! et les mains sont leurs variantes `…1st.nif`, faites pour être vues de près.
//!
//! Le tout est placé de sorte que `Camera1st` tombe sur la caméra et que le +Y du squelette suive
//! le regard, tangage compris : les bras accompagnent la visée vers le haut ou le bas.

use std::collections::HashSet;
use std::sync::Arc;

use super::shaders::{self, ModelVertex};
use super::world::{self, Part, Rig};
use super::{bust, face, CastPart, Renderer};
use crate::formats::esm::{Actor, EsmContents};
use crate::formats::nif::{self, NifTransform};
use crate::game::animator::{self, Animator, Build, Clip, Motion, Stance};
use crate::vfs::VirtualFileSystem;

/// Au plus autant de pièces : le buste, deux mains, le Pip-Boy et l'arme.
const SLOTS: usize = 64;

/// Le nœud de la main droite qui tient l'arme.
const WEAPON_BONE: &str = "Weapon";

/// L'os de l'œil.
const EYE_BONE: &str = "Camera1st";

/// Au-dessus de cette hauteur (en unités, à la pose de liaison des modèles), une forme est sur
/// la tête : le crâne, un chapeau, un masque. Le cou des corps du jeu est vers 100 à 105 et
/// le haut des épaules vers 95 ; les manches et les mains pendent bien plus bas.
const HEAD_LINE: f32 = 102.0;

/// L'angle de vue horizontal sous lequel le jeu dessine les bras : `fDefault1stPersonFOV` de
/// `Fallout_default.ini`, 55°, contre 75° pour le monde. Le moteur du jeu le tient à
/// l'horizontale quel que soit l'écran : en 16:9, c'est 32,6° à la verticale, bien plus serré
/// que nos 70°. Sans en tenir compte, le fusil tiendrait petit au bas de l'image.
const FIRST_PERSON_FOV: f32 = 55.0;

/// Rayon de la sphère englobante autour de l'œil : de quoi contenir un fusil tenu à l'épaule.
const RADIUS: f32 = 90.0;

/// Les bras du joueur. Voir le module.
pub struct Viewmodel {
    rig: Option<Rig>,
    parts: Vec<Part>,
    skinned: Vec<Vec<ModelVertex>>,
    animator: Option<Animator>,
    build: Build,
    owner: Option<u32>,
    slots: Option<(usize, u64)>,
    shown: bool,
    /// L'œil dans le repère du squelette, à la pose de repos.
    eye: [f32; 3],
    weapon: u32,
    weapon_parts: usize,
    /// Tirer et recharger avec l'arme tenue.
    attack: Option<Arc<Clip>>,
    reload: Option<Arc<Clip>>,
    /// Une séquence demandée avant que l'arme soit prête — le tir qui suit `equipitem` dans la
    /// même image —, jouée dès qu'elle l'est.
    pending: Option<Pending>,
}

#[derive(Clone, Copy)]
enum Pending {
    Fire,
    Reload,
}

impl Viewmodel {
    pub fn new() -> Self {
        Self {
            rig: None,
            parts: Vec::new(),
            skinned: Vec::new(),
            animator: None,
            build: Build::Male,
            owner: None,
            slots: None,
            shown: false,
            eye: [0.0, -3.741, 118.0],
            weapon: 0,
            weapon_parts: 0,
            attack: None,
            reload: None,
            pending: None,
        }
    }

    /// Le visage pour lequel les bras sont assemblés, s'ils le sont.
    pub fn owner(&self) -> Option<u32> {
        self.owner
    }

    /// Habille les bras de `actor` : ce qu'il porte, sans la tête, avec les mains de près.
    pub fn rebuild(
        &mut self,
        renderer: &mut Renderer,
        vfs: &VirtualFileSystem,
        contents: &EsmContents,
        actor: &Actor,
        owner: u32,
    ) {
        if self.rig.is_none() {
            self.rig = Rig::first_person(vfs);
        }
        let Some(rig) = self.rig.as_ref() else {
            eprintln!("[Joueur] Squelette de la vue subjective illisible : pas de bras à montrer.");
            return;
        };
        let mut on_head = HashSet::new();
        let dressed = world::dress_actor(contents, actor, owner, &mut on_head);
        let tints = face::SkinTints::new(dressed.models.iter().map(String::as_str));
        let mut parts = Vec::new();
        let mut shown = Vec::new();
        for key in &dressed.models {
            // La tête, les cheveux, les yeux et le chapeau resteraient plantés dans la caméra.
            if on_head.contains(key) {
                continue;
            }
            let key = close_up(vfs, key);
            let mut model = match face::read_model(vfs, contents, &key, &tints) {
                Ok(model) => model,
                Err(e) => {
                    eprintln!("[Joueur] Pièce illisible ({e}) : {key}");
                    continue;
                }
            };
            let rest = world::rest_shapes(rig, &model, false);
            rig.pose(&mut model, rig.idle.start);
            for shape in rest {
                let height = shape.positions.iter().map(|p| p[2]).sum::<f32>() / shape.positions.len().max(1) as f32;
                if height > HEAD_LINE {
                    continue;
                }
                let sub = &model.submeshes[shape.sub];
                if sub.indices.is_empty() {
                    continue;
                }
                parts.push(Part {
                    rig: 0,
                    positions: shape.positions,
                    normals: shape.normals,
                    vertices: world::build_vertices_swaying(sub, world::Sway::None),
                    indices: sub.indices.clone(),
                    hold: shape.hold,
                    texture: bust::texture(renderer, vfs, contents, sub.material.diffuse.as_deref()),
                    two_sided: sub.material.two_sided,
                    alpha_threshold: threshold(&sub.material),
                    flags: world::material_flags(&sub.material),
                    opacity: world::material_opacity(&sub.material),
                    emissive: world::material_emissive(&sub.material),
                });
            }
            shown.push(key);
        }
        let body = parts.len();
        parts.extend(weapon_parts(renderer, vfs, contents, rig, self.weapon));
        self.weapon_parts = parts.len() - body;
        parts.truncate(SLOTS);

        let rest = rig.skeleton.to_world(&crate::game::animation::local_pose(&rig.skeleton, &rig.idle, rig.idle.start));
        if let Some(eye) = rig.skeleton.find(EYE_BONE).and_then(|bone| rest.get(bone)) {
            self.eye = eye.translation;
        }
        self.build = if dressed.female { Build::Female } else { Build::Male };
        self.animator = Some(Animator::new(&rig.moves, self.build, 0.0));
        println!("[Joueur] Bras assemblés : {} pièce(s) de {}.", parts.len(), shown.join(", "));
        self.skinned = vec![Vec::new(); parts.len()];
        self.parts = parts;
        self.owner = Some(owner);
        self.shown = false;
        self.slots = None;
    }

    /// Change l'arme portée, comme [`Avatar::arm`](super::avatar::Avatar::arm), et lit ses
    /// séquences de tir et de rechargement.
    pub fn arm(&mut self, renderer: &mut Renderer, vfs: &VirtualFileSystem, contents: &EsmContents, weapon: u32, out: bool) {
        let Some(rig) = self.rig.as_ref() else { return };
        let record = contents.weapons.get(&weapon);
        let stance = record.map_or(Stance::HandToHand, |w| Stance::of_weapon(w.anim_type));
        if weapon != self.weapon {
            self.parts.truncate(self.parts.len() - self.weapon_parts);
            let mut extra = weapon_parts(renderer, vfs, contents, rig, weapon);
            extra.truncate(SLOTS.saturating_sub(self.parts.len()));
            self.weapon_parts = extra.len();
            self.parts.extend(extra);
            self.skinned = vec![Vec::new(); self.parts.len()];
            self.weapon = weapon;
            self.shown = false;

            let clip = |stem: String| {
                let path = format!(r"{}\{}{stem}.kf", animator::FIRST_PERSON, stance.prefix());
                animator::read_clip(vfs, &rig.skeleton, &path).map(Arc::new)
            };
            let attack = record.map_or(255, |w| w.attack_anim);
            self.attack = attack_stems(attack).into_iter().find_map(|stem| clip(stem.to_string()));
            self.reload = record.and_then(|w| clip(format!("reload{}", reload_letter(w.reload_anim))));
            let seconds = |clip: &Option<Arc<Clip>>| clip.as_ref().map_or("aucune".to_string(), |c| format!("{:.2} s", c.animation.duration()));
            println!("[Joueur] Séquences de l'arme : tir {}, rechargement {}.", seconds(&self.attack), seconds(&self.reload));
        }
        if let Some(animator) = self.animator.as_mut() {
            animator.arm(&rig.moves, stance, out);
        }
        match self.pending.take() {
            Some(Pending::Fire) => self.fire(),
            Some(Pending::Reload) => self.reload(),
            None => {}
        }
    }

    /// Un coup de feu : le recul de l'arme et des bras.
    pub fn fire(&mut self) {
        match (self.animator.as_mut(), self.attack.clone()) {
            (Some(animator), Some(clip)) => animator.perform(clip),
            _ => self.pending = Some(Pending::Fire),
        }
    }

    /// Le rechargement.
    pub fn reload(&mut self) {
        match (self.animator.as_mut(), self.reload.clone()) {
            (Some(animator), Some(clip)) => animator.perform(clip),
            _ => self.pending = Some(Pending::Reload),
        }
    }

    /// Fait avancer les séquences des bras.
    pub fn step(&mut self, dt: f32) {
        let (Some(rig), Some(animator)) = (self.rig.as_ref(), self.animator.as_mut()) else { return };
        if dt > 0.0 {
            animator.step(&rig.moves, self.build, Motion::default(), dt);
        }
    }

    /// Montre les bras devant la caméra en `eye`, qui regarde selon `yaw` et `pitch` (radians,
    /// comme [`Camera`](super::camera::Camera)). Rien tant que l'arme n'est pas en main : arme
    /// rangée, le jeu ne montre pas de bras.
    pub fn show(&mut self, renderer: &mut Renderer, eye: [f32; 3], yaw: f32, pitch: f32, fovy: f32, aspect: f32) {
        let (Some(rig), Some(animator)) = (self.rig.as_ref(), self.animator.as_ref()) else { return };
        if self.parts.is_empty() || !animator.holding() {
            self.hide(renderer);
            return;
        }
        let epoch = renderer.scene_epoch();
        let base = match self.slots {
            Some((base, installed)) if installed == epoch => base,
            _ => {
                let base = renderer.add_cast_slots(SLOTS);
                self.slots = Some((base, epoch));
                self.shown = false;
                base
            }
        };

        let pose = animator.pose(&rig.moves, self.build, &rig.skeleton);
        let mut world = rig.skeleton.to_world(&pose);
        let view = view_transform(eye, yaw, pitch, self.eye);
        for bone in world.iter_mut() {
            *bone = NifTransform::combine(&view, bone);
        }
        let lens = Lens::new(yaw, pitch, eye, fovy, aspect);
        let sphere = (eye, RADIUS * lens.widen);
        for (number, part) in self.parts.iter().enumerate() {
            world::skin_part(part, rig, &world, &mut self.skinned[number]);
            for vertex in self.skinned[number].iter_mut() {
                lens.apply(vertex);
            }
            // Les sommets sont déjà dans le monde : l'instance n'y ajoute rien.
            let mut instance = shaders::create_instance_raw([0.0; 3], [0.0; 3], 1.0, part.alpha_threshold, part.flags);
            // La peau des mains pâlit avec les blessures, comme celle du corps entier.
            renderer.player_skin.apply(&mut instance);
            match self.shown {
                true => {
                    renderer.cast_skin(base + number, renderer.player_skin);
                    renderer.reskin_cast(base + number, &self.skinned[number], sphere, Some(instance.model_matrix));
                }
                false => {
                    instance.tint[3] = part.opacity;
                    instance.emissive = part.emissive;
                    renderer.fill_cast_slot(
                        base + number,
                        Some(CastPart {
                            vertices: &self.skinned[number],
                            indices: &part.indices,
                            texture: part.texture.clone(),
                            two_sided: part.two_sided,
                            instance,
                            sphere,
                            visible_to: f32::INFINITY,
                            fade_band: 1.0,
                        }),
                    );
                }
            }
        }
        if !self.shown {
            for number in self.parts.len()..SLOTS {
                renderer.fill_cast_slot(base + number, None);
            }
        }
        self.shown = true;
    }

    /// Cache les bras : arme rangée, vue à la troisième personne, menu.
    pub fn hide(&mut self, renderer: &mut Renderer) {
        if !self.shown {
            return;
        }
        if let Some((base, installed)) = self.slots
            && installed == renderer.scene_epoch()
        {
            for number in 0..SLOTS {
                renderer.fill_cast_slot(base + number, None);
            }
        }
        self.shown = false;
    }
}

impl Default for Viewmodel {
    fn default() -> Self {
        Self::new()
    }
}

/// La transformation qui pose le squelette des bras sous la caméra : `Camera1st` sur l'œil, le
/// +Y du squelette dans l'axe du regard, son +X vers la droite de l'écran, son +Z vers le haut.
fn view_transform(eye: [f32; 3], yaw: f32, pitch: f32, camera_bone: [f32; 3]) -> NifTransform {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let forward = [cy * cp, sy * cp, sp];
    let right = [sy, -cy, 0.0];
    let up = [
        right[1] * forward[2] - right[2] * forward[1],
        right[2] * forward[0] - right[0] * forward[2],
        right[0] * forward[1] - right[1] * forward[0],
    ];
    let rotation = [
        [right[0], forward[0], up[0]],
        [right[1], forward[1], up[1]],
        [right[2], forward[2], up[2]],
    ];
    let mut view = NifTransform { rotation, translation: [0.0; 3], scale: 1.0 };
    let moved = view.apply_point(camera_bone);
    view.translation = std::array::from_fn(|a| eye[a] - moved[a]);
    view
}

/// Ce qui donne aux bras l'angle de vue du jeu sans toucher à celui du monde : les écarts à
/// l'axe du regard sont agrandis, la profondeur gardée. À l'écran, c'est exactement l'image
/// qu'aurait donnée une caméra à [`FIRST_PERSON_FOV`], et le tampon de profondeur reste juste
/// puisque la distance à l'œil ne change pas.
struct Lens {
    eye: [f32; 3],
    forward: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    /// Le facteur d'agrandissement des écarts : 2,4 en 16:9 avec un monde à 70°.
    widen: f32,
}

impl Lens {
    fn new(yaw: f32, pitch: f32, eye: [f32; 3], fovy: f32, aspect: f32) -> Lens {
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        let forward = [cy * cp, sy * cp, sp];
        let right = [sy, -cy, 0.0];
        let up = [-sp * cy, -sp * sy, cp];
        // La demi-hauteur du champ des bras, à partir de leur demi-largeur et du format.
        let half_height = (FIRST_PERSON_FOV.to_radians() * 0.5).tan() / aspect.max(0.1);
        let widen = (fovy * 0.5).tan() / half_height;
        Lens { eye, forward, right, up, widen: widen.max(1.0) }
    }

    fn apply(&self, vertex: &mut ModelVertex) {
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let d: [f32; 3] = std::array::from_fn(|a| vertex.position[a] - self.eye[a]);
        let (f, r, u) = (dot(d, self.forward), dot(d, self.right), dot(d, self.up));
        let k = self.widen;
        vertex.position = std::array::from_fn(|a| self.eye[a] + f * self.forward[a] + k * (r * self.right[a] + u * self.up[a]));
        // Une normale se transforme par l'inverse transposée : les écarts y sont rétrécis.
        let n = vertex.normal;
        let (f, r, u) = (dot(n, self.forward), dot(n, self.right), dot(n, self.up));
        let n: [f32; 3] = std::array::from_fn(|a| f * self.forward[a] + (r * self.right[a] + u * self.up[a]) / k);
        let length = dot(n, n).sqrt().max(1e-6);
        vertex.normal = n.map(|v| v / length);
    }
}

/// La variante vue de près d'une main : `lefthand.nif` devient `lefthand1st.nif` quand le jeu
/// en a une, ce qui est le cas des mains nues et du gant du Pip-Boy.
///
/// La clé peut porter devant le chemin le préfixe du teint (`pnj:…:`), qu'on garde.
fn close_up(vfs: &VirtualFileSystem, key: &str) -> String {
    let path = match key.starts_with("pnj:") {
        true => key.rsplit_once(':').map_or(key, |(_, path)| path),
        false => key,
    };
    let lower = path.to_ascii_lowercase();
    if lower.ends_with("hand.nif") || lower.ends_with("glove.nif") {
        let near = format!("{}1st.nif", &path[..path.len() - 4]);
        if vfs.exists(&format!(r"meshes\{near}")) || vfs.exists(&near) {
            return format!("{}{near}", &key[..key.len() - path.len()]);
        }
    }
    key.to_string()
}

/// Le seuil de découpe d'un matériau, comme pour le corps du joueur.
fn threshold(material: &nif::NifMaterial) -> f32 {
    match (material.alpha_threshold, material.blend) {
        (Some(threshold), _) => threshold,
        (None, nif::BlendMode::Opaque) => 0.0,
        (None, _) => 0.5,
    }
}

/// Les noms possibles de la séquence de tir, de la plus probable à la moins probable.
///
/// `DNAM`+41 range les tirs de six en six à partir de 26 : `AttackLeft`, `AttackRight`, puis
/// `Attack3` à `Attack8`, et `AttackLoop`. À 255, le jeu choisit lui-même : on essaie alors le
/// tir le plus courant, puis les deux autres.
fn attack_stems(code: u8) -> Vec<&'static str> {
    const NAMES: [&str; 9] =
        ["attackleft", "attackright", "attack3", "attack4", "attack5", "attack6", "attack7", "attack8", "attackloop"];
    let chosen = code.checked_sub(26).filter(|n| n % 6 == 0).and_then(|n| NAMES.get(usize::from(n / 6)).copied());
    let mut stems: Vec<&str> = chosen.into_iter().collect();
    for fallback in ["attack3", "attackright", "attackleft"] {
        if !stems.contains(&fallback) {
            stems.push(fallback);
        }
    }
    stems
}

/// La lettre de la séquence de rechargement : 0 pour `reloada`, 1 pour `reloadb`…
fn reload_letter(code: u8) -> char {
    char::from(b'a' + code.min(25))
}

/// Les pièces de l'arme en vue subjective, accrochées à l'os `Weapon`. Le jeu a souvent un
/// modèle à part pour la vue subjective (`WNAM`), plus détaillé ; à défaut, celui du monde.
fn weapon_parts(renderer: &mut Renderer, vfs: &VirtualFileSystem, contents: &EsmContents, rig: &Rig, weapon: u32) -> Vec<Part> {
    let Some(object) = contents.base_objects.get(&weapon).filter(|o| &o.kind == b"WEAP") else { return Vec::new() };
    let Some(bone) = rig.skeleton.find(WEAPON_BONE) else { return Vec::new() };
    let near = contents
        .weapons
        .get(&weapon)
        .and_then(|w| contents.base_objects.get(&w.first_person))
        .map(|o| o.model.clone())
        .filter(|m| !m.is_empty());
    let path = near.unwrap_or_else(|| object.model.clone());
    let mut model = match vfs.read_mesh(&path).map_err(|e| e.to_string()).and_then(|b| nif::parse(&b).map_err(|e| e.to_string())) {
        Ok(model) => model,
        Err(e) => {
            eprintln!("[Joueur] Arme illisible ({e}) : {path}");
            return Vec::new();
        }
    };
    super::texture::key_materials(&mut model);
    if let Some(root) = model.root.take() {
        for sub in model.submeshes.iter_mut() {
            for position in sub.positions.iter_mut() {
                *position = root.apply_point(*position);
            }
            for normal in sub.normals.iter_mut() {
                *normal = root.apply_normal(*normal);
            }
        }
    }
    let mut parts = Vec::new();
    for sub in &model.submeshes {
        if sub.indices.is_empty() || sub.dismember_cap {
            continue;
        }
        parts.push(Part {
            rig: 0,
            positions: sub.positions.clone(),
            normals: world::normals_or_computed(sub),
            vertices: world::build_vertices_swaying(sub, world::Sway::None),
            indices: sub.indices.clone(),
            hold: world::Hold::Rigid(bone),
            texture: bust::texture(renderer, vfs, contents, sub.material.diffuse.as_deref()),
            two_sided: sub.material.two_sided,
            alpha_threshold: threshold(&sub.material),
            flags: world::material_flags(&sub.material),
            opacity: world::material_opacity(&sub.material),
            emissive: world::material_emissive(&sub.material),
        });
    }
    println!("[Joueur] Arme en vue subjective : {} pièce(s) de {path}.", parts.len());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eye_bone_lands_on_the_camera_and_the_skeleton_looks_ahead() {
        let eye = [100.0, 200.0, 300.0];
        let bone = [0.0, -3.741, 118.0];
        // Regard vers +Y du monde (lacet d'un quart de tour), à l'horizontale.
        let view = view_transform(eye, std::f32::consts::FRAC_PI_2, 0.0, bone);
        let at = view.apply_point(bone);
        assert!((0..3).all(|a| (at[a] - eye[a]).abs() < 1e-3), "{at:?}");
        // Un point devant l'œil, dans le squelette, reste devant lui dans le monde.
        let ahead = view.apply_point([0.0, 50.0, 118.0]);
        assert!((ahead[1] - (eye[1] + 53.741)).abs() < 1e-3 && (ahead[0] - eye[0]).abs() < 1e-3, "{ahead:?}");
        // La droite du squelette est la droite de l'écran : regardant vers +Y, c'est +X.
        let right = view.apply_point([10.0, -3.741, 118.0]);
        assert!((right[0] - (eye[0] + 10.0)).abs() < 1e-3, "{right:?}");
    }

    #[test]
    fn the_lens_widens_around_the_gaze_and_keeps_the_depth() {
        let lens = Lens::new(0.0, 0.0, [0.0; 3], 70f32.to_radians(), 16.0 / 9.0);
        let mut vertex = ModelVertex { position: [50.0, -10.0, 4.0], normal: [0.0, 0.0, 1.0], ..bytemuck::Zeroable::zeroed() };
        lens.apply(&mut vertex);
        assert!((vertex.position[0] - 50.0).abs() < 1e-4, "{:?}", vertex.position);
        assert!((vertex.position[1] + 10.0 * lens.widen).abs() < 1e-3 && (vertex.position[2] - 4.0 * lens.widen).abs() < 1e-3);
        assert!((lens.widen - 2.39).abs() < 0.02, "{}", lens.widen);
        assert!((vertex.normal[2] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn weapon_codes_name_their_sequences() {
        assert_eq!(attack_stems(68)[0], "attack8");
        assert_eq!(attack_stems(32)[0], "attackright");
        assert_eq!(attack_stems(26)[0], "attackleft");
        assert_eq!(attack_stems(255)[0], "attack3");
        assert_eq!(reload_letter(12), 'm');
        assert_eq!(reload_letter(0), 'a');
    }
}
