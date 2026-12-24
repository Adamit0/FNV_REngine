//! Arbres et buissons SpeedTree, silhouettes et maillages lointains des arbres NIF.
//!
//! Le plugin donne la taille de la silhouette, l'archive la recette de croissance
//! ([`crate::formats::spt`]), l'image des rameaux et l'écorce. L'arbre pousse ici une fois par
//! espèce, au chargement : tronc, branches, puis un rameau à chaque extrémité.
//!
//! Le jeu d'origine tourne ses rameaux vers la caméra, et ses arbres lointains sont des panneaux.
//! Les nôtres sont fixes, plantés dans le sens de la branche : le buisson garde son volume quand on
//! tourne autour ou qu'on le regarde de haut, et son ombre ne bouge pas avec l'œil.

use std::f32::consts::TAU;

use crate::formats::esm::Tree;
use crate::formats::nif::{BlendMode, NifMaterial, NifModel, NifSubMesh};
use crate::formats::spt::{self, Leaf, Recipe};
use crate::vfs::VirtualFileSystem;

type Vec3 = [f32; 3];

/// Nom du sous-maillage de bois, qui le distingue des rameaux.
const WOOD: &str = "bois";
/// Les rameaux qu'on ne dessine que de près.
const FILLING: &str = "rameaux de près";
/// Part des rameaux qui restent au loin, et portée des autres en hauteurs d'arbre. À vingt-cinq
/// hauteurs un arbrisseau fait trente pixels : ses rameaux s'y recouvrent sans rien ajouter. Là où
/// ils sont le plus serrés (cellule 4, 3), les garder tous coûtait 0,9 ms par image.
const FAR_SHARE: f32 = 0.45;
const FILLING_REACH: f32 = 25.0;
/// Un rameau fixe montre en moyenne la moitié de sa surface, quand l'original la montre toute :
/// on resserre l'écart entre eux d'autant, soit deux fois plus de rameaux.
const TIGHTER: f32 = 0.7;
/// Garde-fous : une recette de mod pourrait demander des millions de branches.
const MAX_LEAVES: usize = 400;
const MAX_BRANCHES: usize = 20_000;
/// Portée du bois, en rayons de tronc : à cette distance il fait moins d'un pixel de large.
const WOOD_REACH: f32 = 1_000.0;
/// Angle d'or : des branches successives ne se superposent jamais vues du dessus.
const GOLDEN: f32 = 2.399_963;

/// Le bois d'un arbre SpeedTree ?
pub(super) fn is_wood(sub: &NifSubMesh) -> bool {
    sub.name == WOOD
}

/// Distance au-delà de laquelle une partie d'arbre n'apporte plus rien. `None` pour le reste du décor.
pub(super) fn reach(sub: &NifSubMesh) -> Option<f32> {
    match sub.name.as_str() {
        // Le premier anneau est le pied du tronc.
        WOOD => sub.positions.first().map(|&[x, y, _]| x.hypot(y) * WOOD_REACH),
        FILLING => Some(sub.positions.iter().map(|p| p[2]).fold(0.0, f32::max) * FILLING_REACH),
        _ => None,
    }
}

/// `ICON` désigne le feuillage, pas la silhouette. Celle-ci porte le nom
/// du modèle et se trouve dans un autre dossier de l'archive.
fn name(path: &str) -> Option<&str> {
    let (name, ext) = path.rsplit(['\\', '/']).next()?.rsplit_once('.')?;
    let valid = !name.is_empty() && !name.contains(['|', ':']) && ext.eq_ignore_ascii_case("spt");
    valid.then_some(name)
}

pub(super) fn read(vfs: &VirtualFileSystem, path: &str, tree: &Tree) -> Result<NifModel, String> {
    let name = name(path).ok_or_else(|| format!("Nom d'arbre invalide : {path}"))?;
    let silhouette = format!(r"textures\trees\billboards\{name}.dds");
    let outline = outline(vfs, &silhouette, tree.size);
    let grown = grow(vfs, name, tree, outline);
    let submeshes = match grown {
        Some(parts) => parts,
        // Une recette illisible (un mod) : sa silhouette vaut mieux qu'un trou dans le paysage.
        None if vfs.exists(&silhouette) => vec![panels(silhouette, tree.size)],
        None => return Err(format!("Arbre sans recette ni silhouette : {path}")),
    };
    let mut model = NifModel { submeshes, ..Default::default() };
    super::texture::key_materials(&mut model);
    Ok(model)
}

fn grow(vfs: &VirtualFileSystem, name: &str, tree: &Tree, outline: [f32; 2]) -> Option<Vec<NifSubMesh>> {
    let recipe = spt::parse(&vfs.read(&format!(r"trees\{name}.spt")).ok()?)?;
    let leaves = format!(r"textures\trees\leaves\{}", tree.leaves.as_deref()?);
    if leaves.contains('|') || !vfs.exists(&leaves) {
        return None;
    }
    let mut plant = Plant::new(&recipe);
    plant.grow();
    let foliage = plant.foliage();
    let scale = fit(&foliage, outline)?;

    // L'écorce est nommée par le chemin qu'elle avait chez l'auteur.
    let bark = recipe.bark.rsplit(['\\', '/']).next().and_then(|file| file.rsplit_once('.')).map(|(stem, _)| stem);
    let bark = bark.map(|stem| format!(r"textures\trees\branches\{stem}")).filter(|stem| !stem.contains('|'));
    let wood = bark.filter(|stem| vfs.exists(&format!("{stem}.dds"))).map(|stem| {
        let normal = Some(format!("{stem}_n.dds")).filter(|path| vfs.exists(path));
        NifSubMesh {
            name: WOOD.into(),
            material: NifMaterial { diffuse: Some(format!("{stem}.dds")), normal, ..Default::default() },
            ..plant.wood(scale)
        }
    });
    let shades = shades(&foliage, tree.dimming);
    // Les rameaux sont déjà dans un ordre tiré au sort : couper la liste n'en vide aucun côté.
    let far = (foliage.len() as f32 * FAR_SHARE) as usize;
    let mesh = |range: std::ops::Range<usize>| foliage_mesh(leaves.clone(), &foliage[range.clone()], &shades[range], scale);
    let mut parts = vec![mesh(0..far), NifSubMesh { name: FILLING.into(), ..mesh(far..foliage.len()) }];
    parts.extend(wood.filter(|wood| !wood.indices.is_empty()));
    Some(parts)
}

/// Largeur et hauteur réellement peintes dans la silhouette, en unités du monde. L'image laisse du
/// vide autour de la plante : 38 % en haut pour l'arbrisseau des Terres désolées.
fn outline(vfs: &VirtualFileSystem, path: &str, size: [f32; 2]) -> [f32; 2] {
    let image = vfs.read_texture(path).ok().and_then(|bytes| image::load_from_memory(&bytes).ok());
    let Some(image) = image.map(|image| image.into_rgba8()) else { return size };
    let (mut left, mut right, mut top) = (u32::MAX, 0, u32::MAX);
    for (x, y, _) in image.enumerate_pixels().filter(|(_, _, pixel)| pixel[3] > 100) {
        (left, right, top) = (left.min(x), right.max(x + 1), top.min(y));
    }
    if right <= left {
        return size;
    }
    let (width, height) = (image.width() as f32, image.height() as f32);
    [size[0] * (right - left) as f32 / width, size[1] * (height - top as f32) / height]
}

/// Le facteur qui donne au feuillage la taille de la silhouette. L'unité des recettes n'est pas la
/// même d'un arbre à l'autre (8,7 unités du jeu pour l'arbrisseau, 13,7 pour le fusain).
fn fit(foliage: &[Twig], [width, height]: [f32; 2]) -> Option<f32> {
    let mut low = [f32::MAX; 3];
    let mut high = [f32::MIN; 3];
    for corner in foliage.iter().flat_map(|twig| twig.corners) {
        for i in 0..3 {
            low[i] = low[i].min(corner[i]);
            high[i] = high[i].max(corner[i]);
        }
    }
    let across = (high[0] - low[0] + high[1] - low[1]) * 0.5;
    let scale = (width / across * height / high[2]).sqrt();
    (across > 0.0 && high[2] > 0.0 && scale.is_finite() && scale > 0.0).then_some(scale)
}

/// Un rameau posé : ses quatre coins (dans l'ordre de l'image), et la direction dont il vient.
struct Twig {
    corners: [Vec3; 4],
    uvs: [[f32; 2]; 4],
    outward: Vec3,
}

/// Une branche : son niveau, ses points et le rayon à chacun.
struct Branch {
    level: usize,
    points: Vec<(Vec3, f32)>,
}

struct Plant<'a> {
    recipe: &'a Recipe,
    chance: Chance,
    branches: Vec<Branch>,
    tips: Vec<Vec3>,
}

impl<'a> Plant<'a> {
    fn new(recipe: &'a Recipe) -> Self {
        Self { recipe, chance: Chance(u64::from(recipe.seed)), branches: Vec::new(), tips: Vec::new() }
    }

    fn grow(&mut self) {
        self.branch(0, [0.0; 3], [0.0, 0.0, 1.0], 0.0, f32::MAX);
        self.space_out();
    }

    /// Fait pousser une branche depuis `foot`, à la place `t` de son parent, puis ses enfants.
    fn branch(&mut self, number: usize, foot: Vec3, mut along: Vec3, t: f32, parent: f32) {
        let recipe = self.recipe;
        let level = &recipe.levels[number];
        let length = level.length.at(t, self.chance.signed()).max(0.0) * recipe.size;
        if number + 1 == recipe.levels.len() {
            self.tips.push(add(foot, along, length));
            return;
        }
        if self.branches.len() >= MAX_BRANCHES {
            return;
        }

        let segments = level.segments.max(1) as usize;
        let droop = match number {
            0 => 0.0,
            _ => level.gravity.at(t, self.chance.signed()) / segments as f32,
        };
        // Une branche ne sort jamais plus grosse que le bois qui la porte.
        let girth = (level.radius.at(t, self.chance.signed()).max(0.0) * recipe.size).min(parent * 0.75);
        let radius = |u: f32| girth * level.taper.profile(u).clamp(0.0, 1.0);
        let mut points = vec![(foot, radius(0.0))];
        for i in 1..=segments {
            let u = i as f32 / segments as f32;
            let bend = level.disturbance.spread.to_radians() * level.disturbance.profile(u) / (segments as f32).sqrt();
            let shake = [self.chance.signed(), self.chance.signed(), self.chance.signed()];
            along = add(along, shake, bend);
            along[2] -= droop;
            along = unit(along);
            points.push((add(points[i - 1].0, along, length / segments as f32), radius(u)));
        }
        let at = |u: f32| {
            let x = u * segments as f32;
            let i = (x as usize).min(segments - 1);
            let ((a, ra), (b, rb)) = (points[i], points[i + 1]);
            let f = x - i as f32;
            (std::array::from_fn(|k| a[k] + (b[k] - a[k]) * f), unit(sub(b, a)), ra + (rb - ra) * f)
        };

        let next = &recipe.levels[number + 1];
        let span = (level.last - level.first).max(0.0);
        let wanted = level.frequency * length / recipe.size * span;
        let count = (wanted + self.chance.unit()).clamp(0.0, 1_000.0) as usize;
        let mut turn = self.chance.unit() * TAU;
        let children: Vec<_> = (0..count)
            .map(|i| {
                let u = (level.first + span * (i as f32 + self.chance.unit()) / count as f32).clamp(0.0, 1.0);
                let (foot, mut axis, girth) = at(u);
                if length <= 0.0 {
                    axis = along;
                }
                let (side, front) = frame(axis);
                let angle = next.angle.at(u, self.chance.signed()).to_radians();
                turn += GOLDEN;
                let out = add(add([0.0; 3], side, turn.cos()), front, turn.sin());
                (foot, unit(add(add([0.0; 3], axis, angle.cos()), out, angle.sin())), u, girth)
            })
            .collect();
        self.branches.push(Branch { level: number, points });
        for (foot, axis, u, girth) in children {
            self.branch(number + 1, foot, axis, u, girth);
        }
    }

    /// Écarte les rameaux trop serrés, dans un ordre tiré au sort pour n'en vider aucun côté.
    fn space_out(&mut self) {
        for i in (1..self.tips.len()).rev() {
            let j = (self.chance.unit() * (i + 1) as f32) as usize;
            self.tips.swap(i, j.min(i));
        }
        let gap = self.recipe.leaves[0].size[0] * self.recipe.size * self.recipe.spacing * TIGHTER;
        let under = -0.02 * self.recipe.size;
        let mut kept: Vec<Vec3> = Vec::new();
        for &tip in &self.tips {
            if kept.len() == MAX_LEAVES {
                break;
            }
            if tip[2] > under && kept.iter().all(|&other| length(sub(tip, other)) > gap) {
                kept.push(tip);
            }
        }
        self.tips = kept;
    }

    fn foliage(&mut self) -> Vec<Twig> {
        let top = self.tips.iter().map(|tip| tip[2]).fold(0.0, f32::max);
        let heart = [0.0, 0.0, top * 0.15];
        let size = self.recipe.size;
        let tips = std::mem::take(&mut self.tips);
        tips.iter()
            .map(|&tip| {
                let Leaf { origin, size: [width, height], corners } =
                    &self.recipe.leaves[(self.chance.unit() * self.recipe.leaves.len() as f32) as usize % self.recipe.leaves.len()];
                let outward = unit(sub(tip, heart));
                // Un rameau pousse vers le dehors et vers le ciel. Le tirage évite que tous ceux
                // d'un côté aient la même inclinaison, donc que l'ensemble se voie par la tranche.
                let lean = 0.35 + 0.5 * self.chance.unit();
                let mut up = add([0.0, 0.0, 1.0 - lean], outward, lean);
                up = unit(std::array::from_fn(|i| up[i] + 0.25 * self.chance.signed()));
                let (side, front) = frame(up);
                let turn = self.chance.unit() * TAU;
                let right = add(add([0.0; 3], side, turn.cos()), front, turn.sin());
                let place = |x: f32, y: f32| {
                    add(add(tip, right, (x - origin[0]) * width * size), up, (y - origin[1]) * height * size)
                };
                Twig {
                    corners: [place(1.0, 1.0), place(0.0, 1.0), place(0.0, 0.0), place(1.0, 0.0)],
                    uvs: *corners,
                    outward,
                }
            })
            .collect()
    }

    /// Le tronc et les maîtresses branches. Le reste se perd dans les rameaux, qui portent déjà
    /// leur propre bois dans l'image.
    fn wood(&self, scale: f32) -> NifSubMesh {
        let mut mesh = NifSubMesh::default();
        for Branch { level, points } in self.branches.iter().filter(|branch| branch.level < 2) {
            // Un tronc se voit de près, une brindille n'a besoin que de trois faces.
            let sides = match points[0].1 * scale {
                thick if *level == 0 && thick > 12.0 => 10,
                thick if thick > 4.0 => 6,
                _ => 3,
            };
            if points[0].1 <= 0.0 {
                continue;
            }
            let first = mesh.positions.len() as u32;
            let mut run = 0.0;
            for (i, &(center, radius)) in points.iter().enumerate() {
                let before = points[i.saturating_sub(1)].0;
                let after = points[(i + 1).min(points.len() - 1)].0;
                let (side, front) = frame(unit(sub(after, before)));
                run += length(sub(center, before));
                for k in 0..=sides {
                    let turn = k as f32 / sides as f32 * TAU;
                    let normal = add(add([0.0; 3], side, turn.cos()), front, turn.sin());
                    let at = add(center, normal, radius);
                    mesh.positions.push(at.map(|v| v * scale));
                    mesh.normals.push(normal);
                    // L'écorce garde ses proportions quel que soit le diamètre au pied.
                    let around = points[0].1 * TAU;
                    mesh.uvs.push([k as f32 / sides as f32, -run / (around * 2.0)]);
                }
            }
            let row = sides as u32 + 1;
            for i in 0..points.len() as u32 - 1 {
                for k in 0..sides as u32 {
                    let a = first + i * row + k;
                    mesh.indices.extend([a, a + 1, a + row + 1, a, a + row + 1, a + row]);
                }
            }
        }
        mesh
    }
}

/// La lumière qu'il reste à chaque coin de rameau.
///
/// Le cœur d'un arbre reçoit moins de ciel que ses pointes, et le plugin dit combien. Sans cette
/// ombre le chêne vire au vert fluo : sa silhouette est deux fois plus sombre, une fois ôté ce
/// qu'elle doit à son éclairage, que l'image de ses feuilles. Le plancher garde du volume à
/// l'arbrisseau, dont la valeur (0,05) ne se verrait pas.
fn shades(foliage: &[Twig], dimming: f32) -> Vec<[u8; 4]> {
    let dimming = dimming.max(0.25);
    let top = foliage.iter().flat_map(|twig| twig.corners).map(|corner| corner[2]).fold(0.0, f32::max);
    let depth = |corner: Vec3| length([corner[0], corner[1], corner[2] - top * 0.3]);
    let reach = foliage.iter().flat_map(|twig| twig.corners).map(depth).fold(1e-3, f32::max);
    foliage
        .iter()
        .map(|twig| twig.corners.map(|corner| (255.0 * (1.0 - dimming * (1.0 - (depth(corner) / reach).powi(2)))) as u8))
        .collect()
}

fn foliage_mesh(diffuse: String, foliage: &[Twig], shades: &[[u8; 4]], scale: f32) -> NifSubMesh {
    let mut mesh = cutout(diffuse);
    for (twig, shades) in foliage.iter().zip(shades) {
        let first = mesh.positions.len() as u32;
        mesh.positions.extend(twig.corners.map(|corner| corner.map(|v| v * scale)));
        mesh.uvs.extend(twig.uvs);
        mesh.colors.extend(shades.map(|light| [light, light, light, 255]));
        // La lumière prend le feuillage comme une masse ronde. Éclairé feuille à feuille, un
        // rameau sombre croisant un rameau clair laisserait voir la construction.
        mesh.normals.extend([unit(add(twig.outward, [0.0, 0.0, 1.0], 0.5)); 4]);
        mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
    mesh
}

fn cutout(diffuse: String) -> NifSubMesh {
    NifSubMesh {
        material: NifMaterial {
            diffuse: Some(diffuse),
            alpha_threshold: Some(0.5),
            two_sided: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Repli : la silhouette sur deux panneaux fixes en croix. Ils partagent le pied, le vent,
/// la découpe alpha et un seul lot instancié. Aucune collision inventée.
fn panels(diffuse: String, [width, height]: [f32; 2]) -> NifSubMesh {
    let r = width * 0.5;
    let mut mesh = cutout(diffuse);
    for [x, y] in [[r, 0.], [0., r]] {
        let i = mesh.positions.len() as u32;
        mesh.positions.extend([[-x, -y, 0.], [x, y, 0.], [x, y, height], [-x, -y, height]]);
        mesh.uvs.extend([[0., 1.], [1., 1.], [1., 0.], [0., 0.]]);
        // La lumière vient du ciel pour l'ensemble du feuillage. Un panneau
        // sombre croisant un panneau clair laisserait voir la construction.
        mesh.normals.extend([[0., 0., 1.]; 4]);
        mesh.indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
    }
    mesh
}

/// À 36 hauteurs il ne reste qu'une vingtaine de pixels. Sur les douze hauteurs suivantes,
/// les deux panneaux reprennent la place des derniers rameaux.
const PANEL_REACH: f32 = 48.;

/// Portées à l'échelle 1. La plus grande plante borne la grappe, mais chaque pied
/// fait son propre fondu : dans la Mojave, leur taille va du simple au décuple.
#[derive(Clone, Copy)]
pub(super) enum Detail {
    Branches(f32),
    Crown(f32),
    Panels(f32),
}

impl Detail {
    /// Un panneau vertical disparaît vu d'en haut. Au-delà de 60° de plongée, revenir
    /// progressivement au volume, en pleine vue comme dans son ombre.
    fn progress(self, instance: &super::shaders::InstanceRaw, eye: Vec3, distance: f32) -> f32 {
        let [x, y, z, _] = instance.model_matrix[0];
        let scale = length([x, y, z]);
        let (distance, end, start) = match self {
            Self::Branches(end) => (distance, end, 0.6),
            Self::Crown(end) | Self::Panels(end) => {
                let [x, y, _, _] = instance.model_matrix[3];
                let ground = ((x - eye[0]).powi(2) + (y - eye[1]).powi(2)).sqrt();
                (distance.min(2. * ground), end, 0.75)
            }
        };
        let end = end * scale;
        let begin = end * start;
        ((distance - begin) / (end - begin).max(0.001)).clamp(0., 1.)
    }

    pub fn casts(self, instance: &super::shaders::InstanceRaw, eye: Vec3, distance: f32) -> bool {
        (self.progress(instance, eye, distance) >= 0.5) == matches!(self, Self::Panels(_))
    }

    /// Quand le bloc lointain (.bto) entre, il prend les premières cases de la trame.
    /// Garder alors exactement le fondu sortant du décor, y compris son signe. Même en
    /// plongée, un seul des deux modèles lui cède la place, celui qui porte l'ombre.
    pub fn fade(self, instance: &super::shaders::InstanceRaw, eye: Vec3, distance: f32, outer: f32) -> Option<f32> {
        if outer < 0. {
            return (outer > -1. && self.casts(instance, eye, distance)).then_some(outer);
        }
        let t = self.progress(instance, eye, distance);
        if matches!(self, Self::Panels(_)) {
            (t > 0.).then_some(t)
        } else {
            (t < 1.).then_some(if t > 0. { -t } else { 1. })
        }
    }
}

/// Préparer la texture avec le même seuil alpha que le feuillage (y compris ses petits mips).
/// Un arbre de repli a déjà des panneaux. Seuls les arbres qui ont poussé ont une cime.
pub(super) fn distant(path: &str, tree: &Tree, source: &[NifSubMesh]) -> Option<NifSubMesh> {
    if !source.iter().any(|part| part.name == FILLING) {
        return None;
    }
    let diffuse = format!(r"textures\trees\billboards\{}.dds", name(path)?);
    let mut model = NifModel { submeshes: vec![panels(diffuse, tree.size)], ..Default::default() };
    super::texture::key_materials(&mut model);
    model.submeshes.pop()
}

/// Le maillage voisin de l'arbre, distinct du bloc .bto qui rassemble tout un quartier.
/// Les cinq arbres de Josué de la Mojave y passent de 878–5052 triangles à 8–40.
pub(super) fn simpler(vfs: &VirtualFileSystem, path: &str, source: &[NifSubMesh]) -> Option<Vec<NifSubMesh>> {
    let (stem, ext) = path.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("nif") || !stem.split(['\\', '/']).any(|dir| dir.eq_ignore_ascii_case("trees")) {
        return None;
    }
    if !source.iter().all(fixed) || !source.iter().any(|s| s.material.alpha_threshold.is_some()) {
        return None;
    }
    let bytes = vfs.read_mesh(&format!("{stem}_lod.nif")).ok()?;
    let mut model = crate::formats::nif::parse(&bytes).ok()?;
    let triangles = source.iter().map(NifSubMesh::triangle_count).sum::<usize>();
    if model.is_empty() || !model.particle_systems.is_empty() || model.triangle_count() >= triangles {
        return None;
    }
    for sub in &mut model.submeshes {
        if !fixed(sub) {
            return None;
        }
        // Les arbres de Josué et les palmiers portent un test à zéro. Employé seul,
        // le panneau serait un rectangle plein, même dans le vide entre les branches.
        let mat = &mut sub.material;
        if let Some(threshold) = &mut mat.alpha_threshold {
            if *threshold == 0. {
                *threshold = 0.5;
            }
            mat.blend = BlendMode::Opaque;
        }
    }
    super::texture::key_materials(&mut model);
    Some(model.submeshes)
}

fn fixed(sub: &NifSubMesh) -> bool {
    let mat = &sub.material;
    sub.animation.is_empty() && sub.skin.is_none() && !sub.dismember_cap
        && !sub.indices.is_empty() && sub.uvs.len() == sub.positions.len()
        && mat.diffuse.is_some() && !mat.unlit && !mat.grass && mat.alpha >= 1.
        && match mat.blend {
            BlendMode::Opaque => true,
            BlendMode::Alpha => mat.alpha_threshold.is_some(),
            BlendMode::Additive => false,
        }
}

/// N'intercaler la silhouette que si les deux fondus sont disjoints, même pour le plus grand pied.
pub(super) fn handoff(height: f32, scale: f32, fade_start: f32, whole: bool) -> Option<f32> {
    // Les maillages du jeu conservent le tronc et les plans inclinés du feuillage.
    let end = height * if whole { 32. } else { PANEL_REACH };
    (end > 0. && end * scale <= fade_start).then_some(end)
}

/// Tirages reproductibles (SplitMix64) : une espèce a la même forme à chaque partie.
struct Chance(u64);

impl Chance {
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

fn add(a: Vec3, b: Vec3, by: f32) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i] * by)
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn length(v: Vec3) -> f32 {
    v.iter().map(|c| c * c).sum::<f32>().sqrt()
}

fn unit(v: Vec3) -> Vec3 {
    match length(v) {
        l if l > 1e-6 => v.map(|c| c / l),
        _ => [0.0, 0.0, 1.0],
    }
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Deux directions perpendiculaires à l'axe et entre elles.
fn frame(axis: Vec3) -> (Vec3, Vec3) {
    let side = unit(cross(axis, if axis[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] }));
    (side, cross(axis, side))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sapling() -> Recipe {
        spt::parse(&spt::tests::sapling()).unwrap()
    }

    #[test]
    fn names_come_from_the_model() {
        for path in [r"\Saule.spt", "arbres/Saule.SPT", "Saule.SpT"] {
            assert_eq!(name(path), Some("Saule"));
        }
        for path in ["Saule.nif", ".spt", r"\", "a|b.spt"] {
            assert_eq!(name(path), None);
        }
    }

    #[test]
    fn a_tree_grows_the_same_way_every_time_and_to_the_size_of_its_outline() {
        let recipe = sapling();
        let foliage = |recipe| {
            let mut plant = Plant::new(recipe);
            plant.grow();
            plant.foliage()
        };
        let twigs = foliage(&recipe);
        assert!(twigs.len() > 5, "{}", twigs.len());
        assert!(twigs.iter().zip(foliage(&recipe)).all(|(a, b)| a.corners == b.corners));

        let scale = fit(&twigs, [200.0, 200.0]).unwrap();
        let mesh = foliage_mesh("rameau.dds".into(), &twigs, &shades(&twigs, 0.7), scale);
        let top = mesh.positions.iter().map(|p| p[2]).fold(0.0, f32::max);
        assert!((100.0..400.0).contains(&top), "{top}");
        assert!(mesh.indices.iter().all(|&i| (i as usize) < mesh.positions.len()));
        assert!(mesh.positions.iter().flatten().all(|v| v.is_finite()));
        assert!(fit(&[], [200.0, 200.0]).is_none());
        assert_eq!(mesh.colors.len(), mesh.positions.len());
        assert!(mesh.colors.iter().any(|c| c[0] < 150) && mesh.colors.iter().any(|c| c[0] > 250));
    }

    #[test]
    fn a_bush_seen_from_above_is_not_a_cross() {
        // Vus du dessus, les rameaux doivent couvrir du terrain et partir dans tous les sens.
        let recipe = sapling();
        let mut plant = Plant::new(&recipe);
        plant.grow();
        let mut turned = [0; 4];
        for twig in plant.foliage() {
            let across = sub(twig.corners[0], twig.corners[1]);
            turned[(across[1].atan2(across[0]).rem_euclid(TAU / 2.0) / (TAU / 8.0)) as usize % 4] += 1;
            let normal = unit(cross(across, sub(twig.corners[1], twig.corners[2])));
            assert!(normal.iter().all(|v| v.is_finite()));
        }
        assert!(turned.iter().all(|&count| count > 0), "{turned:?}");
    }

    #[test]
    fn branches_never_outgrow_the_wood_that_bears_them() {
        let recipe = sapling();
        let mut plant = Plant::new(&recipe);
        plant.grow();
        let trunk = plant.branches[0].points[0].1;
        assert!(plant.branches.len() > 1);
        assert!(plant.branches[1..].iter().all(|branch| branch.points[0].1 <= trunk));
        let wood = NifSubMesh { name: WOOD.into(), ..plant.wood(2.0) };
        assert!((reach(&wood).unwrap() - trunk * 2.0 * WOOD_REACH).abs() < 1.0);
        assert_eq!(reach(&cutout("rameau.dds".into())), None);
    }

    #[test]
    fn one_crown_and_one_shadow_throughout_the_handoff() {
        use crate::render::shaders::create_instance_raw;
        let (near, far) = (Detail::Crown(4800.), Detail::Panels(4800.));
        let share = |fade: Option<f32>| match fade {
            None => 0.,
            Some(f) if f < 0. => 1. + f,
            Some(f) => f,
        };
        for scale in [0.3, 1., 3.] {
            let bush = create_instance_raw([0.; 3], [0.1, 0., 1.6], scale, 0.5, 0);
            for step in 0..=120 {
                let distance = step as f32 * 50. * scale;
                let eye = [distance, 0., 100.];
                let a = near.fade(&bush, eye, distance, 1.);
                let b = far.fade(&bush, eye, distance, 1.);
                assert!((share(a) + share(b) - 1.).abs() < 1e-6);
                assert_ne!(near.casts(&bush, eye, distance), far.casts(&bush, eye, distance));
                if step == 84 {
                    assert!((a.unwrap() + 0.5).abs() < 1e-5);
                    assert_eq!(a, b.map(|f| -f));
                }
            }
        }
    }

    #[test]
    fn no_flat_cross_from_above_and_no_second_tree_at_the_horizon() {
        let bush = crate::render::shaders::InstanceRaw::default();
        let (near, far) = (Detail::Crown(4800.), Detail::Panels(4800.));
        let above = [0., 0., 9000.];
        assert_eq!(near.fade(&bush, above, 9000., -0.25), Some(-0.25));
        assert_eq!(far.fade(&bush, above, 9000., -0.25), None);
        let ahead = [9000., 0., 0.];
        assert_eq!(near.fade(&bush, ahead, 9000., -0.25), None);
        // Devant un bloc lointain (.bto), chaque case appartient à une seule version.
        // Une simple égalité de surfaces n'exclut ni les trous ni les recouvrements.
        let drawn = |fade: Option<f32>, cell: f32| {
            fade.is_some_and(|f| if f < 0. { cell >= -f } else { cell < f })
        };
        for eye in [above, ahead, [2100., 0., 8800.]] {
            for i in 1..=16 {
                let block = i as f32 / 16.;
                let a = near.fade(&bush, eye, 9000., -block);
                let b = far.fade(&bush, eye, 9000., -block);
                for j in 0..16 {
                    let cell = (j as f32 + 0.5) / 16.;
                    let count = [drawn(a, cell), drawn(b, cell), cell < block].into_iter().filter(|&on| on).count();
                    assert_eq!(count, 1, "œil {eye:?}, bloc {block}, case {cell}");
                }
            }
        }
        assert_eq!(handoff(100., 2., 9600., false), Some(4800.));
        assert_eq!(handoff(100., 2., 9599., false), None);
        let tree = Tree { size: [120., 300.], leaves: None, dimming: 0. };
        let fallback = panels("arbre.dds".into(), tree.size);
        assert!(distant("arbre.spt", &tree, &[fallback]).is_none());
    }

    #[test]
    fn branch_reach_is_per_plant() {
        let detail = Detail::Branches(2000.);
        let eye = [2400., 0., 0.];
        let small = crate::render::shaders::InstanceRaw::default();
        let large = crate::render::shaders::create_instance_raw([0.; 3], [0.; 3], 2., 0.5, 0);
        assert_eq!(detail.fade(&small, eye, 2400., 1.), None);
        assert_eq!(detail.fade(&large, eye, 2400., 1.), Some(1.));
        assert_eq!(detail.fade(&large, eye, 3200., 1.), Some(-0.5));
    }

    #[test]
    fn both_panels_start_at_the_root_with_the_foot_of_the_image() {
        let mesh = panels("arbre.dds".into(), [120., 320.]);
        assert_eq!(mesh.triangle_count(), 4);
        assert!(mesh.material.two_sided);
        assert_eq!(mesh.material.alpha_threshold, Some(0.5));
        assert!(mesh.indices.iter().all(|&i| (i as usize) < mesh.positions.len()));
        assert_eq!(mesh.positions.len(), mesh.uvs.len());
        for (&[x, y, z], &[_, v]) in mesh.positions.iter().zip(&mesh.uvs) {
            assert_eq!(x.abs() + y.abs(), 60.);
            assert_eq!(z, (1. - v) * 320.);
        }
    }

    #[test]
    #[ignore = "nécessite les archives de Fallout New Vegas"]
    fn installed_native_trees_keep_their_bark_and_cutout() {
        let vfs = VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
        for path in [r"landscape\trees\TreeJoshANV.nif", r"trees\NV_JTown_Trees\NV_RedCed02.nif"] {
            let model = crate::formats::nif::parse(&vfs.read_mesh(path).unwrap()).unwrap();
            let parts = simpler(&vfs, path, &model.submeshes).unwrap();
            assert!(parts.iter().map(NifSubMesh::triangle_count).sum::<usize>() < model.triangle_count());
            let mut cutouts = 0;
            for part in &parts {
                let key = part.material.diffuse.as_ref().unwrap();
                let bytes = vfs.read_texture(key.split('|').next().unwrap()).unwrap();
                let image = crate::render::texture::prepare(bytes, true).unwrap();
                if part.material.alpha_threshold.is_some() {
                    assert!(crate::render::texture::silhouette(key, &image), "{path}");
                    cutouts += 1;
                }
            }
            assert_eq!(cutouts, 1, "{path}");
        }
    }

    #[test]
    #[ignore = "nécessite les archives et le plugin de Fallout New Vegas"]
    fn installed_speedtrees_grow_from_their_recipe() {
        let data = crate::vfs::installed_data();
        let vfs = VirtualFileSystem::mount(&data).unwrap();
        let esm = crate::formats::esm::load(&data.join(crate::DEFAULT_ESM)).unwrap();
        assert!(!esm.trees.is_empty());
        for (path, tree) in &esm.trees {
            let model = read(&vfs, path, tree).unwrap();
            let (low, high) = model.bounding_box();
            let triangles: Vec<_> = model.submeshes.iter().map(|sub| (sub.name.clone(), sub.triangle_count())).collect();
            println!("{path} : panneau {:?}, boîte {low:?} {high:?}, {triangles:?}", tree.size);
            // Le bois et les rameaux, et non les panneaux de repli.
            assert_eq!(model.submeshes.len(), 3, "{path}");
            let panel = distant(path, tree, &model.submeshes).unwrap();
            assert_eq!(panel.triangle_count(), 4);
            assert!(panel.material.diffuse.as_ref().unwrap().ends_with("|128"));
            let twigs = model.submeshes[0].triangle_count() + model.submeshes[1].triangle_count();
            assert!((80..=2 * MAX_LEAVES).contains(&twigs), "{path}");
            assert!(high[2] > tree.size[1] * 0.4 && high[2] < tree.size[1] * 1.3, "{path}");
            assert!(model.collision.is_empty());
            for sub in &model.submeshes {
                let key = sub.material.diffuse.as_deref().unwrap();
                let bytes = vfs.read_texture(key.split('|').next().unwrap()).unwrap();
                assert!(crate::formats::dds::parse(bytes).is_some());
            }
        }
    }
}
