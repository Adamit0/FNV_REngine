//! Monter une cellule close : entrer dans un bâtiment.
//!
//! **Pourquoi ce n'est pas le chargeur de zone en plus petit.** Les 388 cellules closes du jeu
//! partagent un unique repère et s'y chevauchent sans gêne : le Prospector Saloon et le sous-sol de
//! la REPCONN occupent tous deux les environs de Z = 3 500. Aucun test de distance ne saurait donc
//! trancher entre deux intérieurs, ni entre un intérieur et la Mojave — seule l'appartenance le
//! peut, et c'est ce que porte [`super::GroupUpload::location`].
//!
//! **Ce qu'une pièce n'a pas.** Pas de relief, pas d'herbe, pas de niveau de détail lointain, pas
//! de fondu par taille : à quinze mètres de mur à mur, tout ce qui est dans la pièce est visible,
//! et l'effacer par la distance ne ferait que trouer le décor. Le chemin est donc franchement plus
//! court que celui du dehors, et c'est la cellule qui le veut, pas un raccourci.
//!
//! **Rien n'est démonté en ressortant.** Les lots restent en mémoire vidéo et cessent d'être
//! soumis. Revenir dans le saloon est alors instantané, là où reconstruire la Mojave à chaque
//! sortie coûterait dix secondes. Une cellule pèse quelques mégaoctets ; on paie cette mémoire-là
//! plutôt que l'attente.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use rayon::prelude::*;

use crate::audio::Emitter;
use crate::formats::esm;
use crate::formats::nif;
use crate::game::activate::Reachables;
use crate::game::collision::CollisionWorld;
use crate::game::navigation::Navigation;
use crate::game::script;
use crate::game::sky::Atmosphere;
use crate::render::texture::PreparedTexture;
use crate::vfs::VirtualFileSystem;

use super::camera::SceneLight;
use super::fixtures::{self, Fixtures};
use super::shaders;
use super::world::{
    self, Cast, ModelPlacements, PeopleStats, Placement, RestShape, Rig, Sway, material_emissive,
    material_flags, material_opacity, scene_light, skip_reason, submesh_bounding_sphere,
    surface_layer, transform_point,
};
use super::{GroupUpload, Renderer};

/// Une cellule close montée, prête à être habitée.
pub struct Mounted {
    /// Le numéro que portent ses lots dans le renderer. Jamais 0, qui est le monde extérieur.
    pub location: u16,
    /// Ce que le joueur doit lire du lieu — « Prospector Saloon » — déjà traduit.
    pub name: String,
    /// Les murs et les meubles de cette pièce, et rien d'autre : le décor de la Mojave n'y a pas
    /// sa place, et l'y laisser ferait buter le joueur sur un rocher qui est ailleurs.
    pub collision: CollisionWorld,
    /// Ses portes, ses coffres et ses interrupteurs, prêts à jouer leurs séquences.
    pub fixtures: Fixtures,
    /// Ce qu'on peut viser ici. À part, pour la même raison que la collision.
    pub reachables: Reachables,
    pub lights: Vec<SceneLight>,
    pub emitters: Vec<Emitter>,
    pub atmosphere: Atmosphere,
    /// Les habitants de la pièce, et de quoi faire respirer ceux qui sont près du joueur.
    ///
    /// Une scène à part de celle du dehors, avec ses propres emplacements de rendu : les deux ne
    /// se dessinent jamais ensemble, et ressortir ne doit rien réinstaller. `None` sans squelette
    /// lu, ou dans une pièce vide.
    pub cast: Option<Cast>,
}

/// Ce qu'un montage a coûté et rapporté. Seul le compte rendu les lit : ils sont là pour être
/// affichés, pas consommés.
#[derive(Debug, Default, Clone, Copy)]
struct MountStats {
    references: usize,
    models: usize,
    models_missing: usize,
    textures_new: usize,
    textures_reused: usize,
    submeshes: usize,
    triangles: usize,
    solid_bodies: usize,
    actors: usize,
    /// Habitants dont le corps n'a pas pu être assemblé : ni race exploitable, ni modèle propre.
    actors_without_body: usize,
    scripted: usize,
}

/// Modèle lu, prêt à être découpé en lots.
struct Prepared {
    path: String,
    submeshes: Vec<nif::NifSubMesh>,
    collision: nif::CollisionMesh,
    placements: Vec<Placement>,
    /// Les formes animables, dans leur posture d'origine : vide hors des corps d'habitants.
    rest: Vec<RestShape>,
}

/// Lit une cellule close et l'installe dans le renderer sous son propre numéro de lieu.
///
/// `rig` sert à mettre les habitants dans leur pose de repos, puis à les animer ; sans lui ils
/// restent bras écartés et immobiles, ce qui reste préférable à ne pas les montrer du tout.
pub fn mount(
    renderer: &mut Renderer,
    vfs: &VirtualFileSystem,
    contents: &esm::EsmContents,
    machine: &mut script::Machine,
    rig: Option<&Arc<Rig>>,
    cell: u32,
    location: u16,
) -> Result<Mounted, String> {
    let interior = contents
        .interiors
        .get(&cell)
        .ok_or_else(|| format!("la cellule 0x{cell:08X} n'est pas une cellule close du plugin"))?;
    let started = Instant::now();

    super::water::mount_room(renderer, vfs, contents, cell, location, &interior.references);
    let mut stats = MountStats::default();
    let mut by_model: ModelPlacements = HashMap::new();
    // La référence de ce qui peut s'ouvrir, par modèle et par rang : la lecture parallèle réordonne
    // les modèles, jamais les poses de l'un d'eux.
    let mut openables: HashMap<(String, usize), u32> = HashMap::new();
    let mut lights = Vec::new();
    let mut emitters = Vec::new();
    let mut reachables = Reachables::new(contents);
    let mut on_head: HashSet<String> = HashSet::new();
    let mut people = PeopleStats::default();

    for reference in &interior.references {
        if reference.initially_disabled {
            continue;
        }
        stats.references += 1;
        collect(contents, machine, reference, &mut reachables, &mut lights, &mut emitters, &mut stats);

        if contents.lights.contains_key(&reference.base_id) {
            continue;
        }
        match contents.base_objects.get(&reference.base_id) {
            Some(base) if skip_reason(&base.model).is_none() => {
                let placements = by_model.entry(base.model.clone()).or_default();
                if fixtures::may_move(contents, reference.base_id) {
                    openables.insert((base.model.clone(), placements.len()), reference.form_id);
                }
                placements.push((reference.position, reference.rotation, reference.scale));
            }
            _ => {}
        }
    }

    // Les habitants. Leur corps s'assemble comme dehors — la race donne le torse et les mains, les
    // vêtements portés remplacent ce qu'ils couvrent — puis rejoint `by_model` comme un meuble :
    // c'est sa statue, qu'il garde tant qu'il n'est pas en scène.
    // Les repères de la pièce, pour les paquets d'IA qui en désignent un.
    let landmarks: HashMap<u32, ([f32; 3], u32)> = interior
        .references
        .iter()
        .chain(&interior.actors)
        .map(|reference| (reference.form_id, (reference.position, reference.linked)))
        .collect();
    for actor_ref in &interior.actors {
        // Un désactivé au départ rejoint la foule, absent : c'est la machine qui dira quand il
        // paraît. Il n'est rien d'autre ici tant qu'il n'a pas paru.
        if !actor_ref.initially_disabled {
            stats.references += 1;
            collect(contents, machine, actor_ref, &mut reachables, &mut lights, &mut emitters, &mut stats);
        }
        world::enlist(contents, cell, actor_ref, &landmarks, &mut by_model, &mut on_head, &mut people);
    }
    stats.actors = people.population();
    stats.actors_without_body = people.without_body();

    // Les squelettes : celui des humanoïdes, et celui de chaque sorte de créature de la pièce
    // (Rex, chez le King).
    let rigs = rig.map(|rig| world::Rigs::load(rig.clone(), vfs, &people.skeletons));

    // --- Maillages, en parallèle ---
    let tints = super::face::SkinTints::new(by_model.keys().map(String::as_str));
    let read: Vec<Result<Prepared, (String, String)>> = by_model
        .into_par_iter()
        .map(|(path, placements)| {
            let parsed = super::face::read_model(vfs, contents, &path, &tints)
                .and_then(|model| match model.is_empty() {
                    true => Err("aucune géométrie affichable".to_string()),
                    false => Ok(model),
                });
            let mut model = match parsed {
                Ok(model) => model,
                Err(reason) => return Err((path, reason)),
            };
            // Une chevelure n'est pas rangée à la taille du personnage mais à celle d'un crâne,
            // autour de l'origine : posée telle quelle, elle ferait un tas de cheveux entre les
            // pieds. Elle s'accroche à l'os de la tête, comme dehors.
            //
            // La posture d'origine d'un corps est mise de côté avant la pose, qui l'écrase : c'est
            // d'elle que la scène animée repart à chaque image.
            let mut rest = Vec::new();
            if let Some(rig) = rigs.as_ref().and_then(|rigs| rigs.for_model(&path)) {
                let on_head = on_head.contains(&path);
                let worn = people.wearers(&path).is_some();
                if worn {
                    rest = world::living_shapes(rig, &model, on_head, true, &tints.motion, &path);
                }
                match on_head {
                    true => rig.attach(&mut model, world::HEAD_BONE, rig.idle.start),
                    false => rig.pose(&mut model, rig.idle.start, worn),
                };
            }
            Ok(Prepared {
                path,
                submeshes: model.submeshes,
                collision: model.collision,
                placements,
                rest,
            })
        })
        .collect();

    let mut prepared = Vec::with_capacity(read.len());
    let mut unreadable = Vec::new();
    for outcome in read {
        match outcome {
            Ok(model) => prepared.push(model),
            Err(failure) => unreadable.push(failure),
        }
    }
    stats.models = prepared.len();
    stats.models_missing = unreadable.len();
    unreadable.sort();
    for (path, reason) in unreadable.iter().take(5) {
        eprintln!("[Cellule]   modèle ignoré ({reason}) : {path}");
    }

    // --- Textures : seulement celles que le monde extérieur n'a pas déjà téléversées ---
    //
    // Un intérieur partage beaucoup avec le dehors — les bois, les métaux, les tissus — et le
    // gestionnaire de textures range les siennes par chemin. Ne décoder que les nouvelles, c'est
    // payer une porte de saloon et non la moitié d'un atlas de la Mojave.
    let mut wanted: HashSet<String> = HashSet::new();
    for model in &prepared {
        for sub in &model.submeshes {
            if let Some(path) = sub.material.diffuse.as_ref() {
                if renderer.textures.get(path).is_none() {
                    wanted.insert(path.clone());
                } else {
                    stats.textures_reused += 1;
                }
            }
        }
    }
    stats.textures_new = wanted.len();

    let supports_bc = renderer.textures.supports_bc();
    let decoded: Vec<(String, PreparedTexture)> = wanted
        .into_par_iter()
        .filter_map(|path| {
            super::face::read_texture(vfs, contents, &path, supports_bc).map(|prepared| (path, prepared))
        })
        .collect();

    // Quelles textures ne portent aucune transparence : un matériau qui demande un mélange alpha
    // sur une image pleine donne le même pixel qu'un opaque, et coûte le tri en moins.
    let mut opaque_textures: HashSet<String> = HashSet::new();
    for (path, image) in decoded {
        if !image.has_alpha() {
            opaque_textures.insert(path.clone());
        }
        renderer.textures.insert(&renderer.device, &renderer.queue, &path, image);
    }

    // --- Décor solide ---
    //
    // Tout est statique ici, y compris ce que le fichier Havok déclare libre de bouger : une
    // bouteille sur un comptoir devient un obstacle plutôt qu'un corps simulé. C'est un manque
    // assumé — la physique numérote ses corps pour un seul monde à la fois, et deux mondes montés
    // ensemble se disputeraient ces numéros.
    let mut collision = CollisionWorld::default();
    // Les mécanismes, eux, bougent : leurs corps vont un par un, avec le nœud qui les porte.
    let openable_models: HashSet<&String> = openables.keys().map(|(path, _)| path).collect();
    let mechanisms = fixtures::load_mechanisms(vfs, openable_models.into_iter());
    let mut fixtures = Fixtures::default();
    let mut fixture_base: HashMap<&str, u32> = HashMap::new();
    for model in &prepared {
        if let Some(mechanism) = mechanisms.get(&model.path).filter(|m| m.parts() == model.submeshes.len()) {
            let shapes = Fixtures::shapes(mechanism, &mut collision);
            let parts = mechanism.parts() as u32;
            let base = renderer.claim_bodies(parts * model.placements.len() as u32);
            fixture_base.insert(&model.path, base);
            for (slot, &placement) in model.placements.iter().enumerate() {
                let form = openables.get(&(model.path.clone(), slot)).copied().unwrap_or(0);
                fixtures.install(form, mechanism, &shapes, placement, base + parts * slot as u32, &mut collision);
            }
            continue;
        }
        let Some(shape) = collision.add_shape(&model.collision.vertices, &model.collision.triangles)
        else {
            continue;
        };
        for &(position, rotation, scale) in &model.placements {
            collision.place(shape, position, shaders::placement_rotation(rotation), scale);
        }
    }
    stats.solid_bodies = collision.body_count();

    // --- Lots ---
    //
    // Les statues des habitants reçoivent des numéros de corps, pris à la suite de ceux du dehors
    // et des pièces déjà montées : c'est par eux que la scène animée les escamote.
    let handle_base = renderer.claim_bodies(people.population() as u32);
    for model in &prepared {
        // Un modèle que la pièce pose *aussi* comme meuble romprait l'alignement entre instances
        // et porteurs : on renonce alors à l'escamotage plutôt que de cacher le mauvais objet.
        let bodies: Vec<u32> = people
            .wearers(&model.path)
            .filter(|wearers| wearers.len() == model.placements.len())
            .map(|wearers| wearers.iter().map(|&who| handle_base + who as u32).collect())
            .unwrap_or_default();
        for (part, sub) in model.submeshes.iter().enumerate() {
            if sub.dismember_cap {
                continue;
            }
            let Some(texture) = sub
                .material
                .diffuse
                .as_ref()
                .and_then(|path| renderer.textures.get(path))
            else {
                continue;
            };

            let solid = sub.material.alpha >= 1.0
                && sub.material.diffuse.as_ref().is_some_and(|p| opaque_textures.contains(p));
            let blend = if solid { nif::BlendMode::Opaque } else { sub.material.blend };
            let alpha_threshold = match solid {
                true => 0.0,
                false => sub.material.alpha_threshold.unwrap_or(0.0),
            };
            let flags = material_flags(&sub.material);
            let opacity = material_opacity(&sub.material);
            let emissive = material_emissive(&sub.material);
            let (local_center, local_radius) = submesh_bounding_sphere(sub);

            let mut instances = Vec::with_capacity(model.placements.len());
            let mut spheres = Vec::with_capacity(model.placements.len());
            for &(position, rotation, scale) in &model.placements {
                let mut raw =
                    shaders::create_instance_raw(position, rotation, scale, alpha_threshold, flags);
                raw.tint[3] = opacity;
                raw.emissive = emissive;
                let center = transform_point(&raw.model_matrix, local_center);
                let radius = local_radius * scale.abs().max(1e-3);
                instances.push(raw);
                spheres.push((center, radius));
            }
            stats.submeshes += 1;
            stats.triangles += sub.triangle_count() * instances.len();

            renderer.add_group(GroupUpload {
                vertices: world::build_vertices_swaying(sub, Sway::None),
                indices: sub.indices.clone(),
                texture,
                blend,
                layer: surface_layer(blend, alpha_threshold),
                two_sided: sub.material.two_sided,
                instances,
                instance_spheres: spheres,
                mobile: match fixture_base.get(model.path.as_str()) {
                    Some(&base) => world::part_handles(base, model.submeshes.len(), part, model.placements.len()),
                    None => bodies.clone(),
                },
                particles: None,
                animation: sub.animation.clone(),
                // Aucune disparition par la distance : une pièce tient dans la portée du regard,
                // et effacer son fond y ferait un trou au lieu d'économiser quoi que ce soit.
                visible_from: 0.0,
                visible_to: f32::INFINITY,
                fade_band: super::LOD_FADE_BAND,
                location,
            });
        }
    }

    // La scène animée, dont les emplacements se réservent avant le tri des lots, qui est aussi ce
    // qui construit leur index. Pas de plan de marche : les maillages de navigation des pièces ne
    // sont pas lus, et leurs habitants respirent à leur place en suivant le joueur du regard.
    let cast = match rigs {
        Some(rigs) if people.population() > 0 => {
            let textures = &renderer.textures;
            let mut cast = Cast::assemble(
                rigs,
                prepared.iter().map(|m| (m.path.as_str(), &m.submeshes[..], &m.rest[..])),
                &|path| textures.get(path),
                &opaque_textures,
                people,
                handle_base,
                // Aucun fondu, comme pour le reste de la pièce.
                &|_| (f32::INFINITY, super::LOD_FADE_BAND),
                Arc::new(Navigation::build(&[])),
            );
            cast.set_seats(world::seats_of(vfs, contents, &interior.references));
            cast.reserve(renderer, location);
            Some(cast)
        }
        _ => None,
    };
    renderer.finalize_scene();

    let mut atmosphere = Atmosphere::indoors(&interior.lighting);
    atmosphere.key = Some(room_light(&atmosphere, &lights));

    let name = match interior.name.is_empty() {
        true => interior.editor_id.clone(),
        false => interior.name.clone(),
    };
    println!(
        "[Cellule] « {name} » montée en {:.2?} : {} référence(s), {} modèle(s) ({} illisible(s)), \
         {} sous-maillage(s), {} triangle(s), {} texture(s) neuve(s) et {} déjà là, \
         {} coque(s) solide(s), {} habitant(s) ({} sans corps), {} script(s), {} lumière(s), \
         lumière moyenne {:.2} contre 0,46 dehors à midi.",
        started.elapsed(),
        stats.references,
        stats.models,
        stats.models_missing,
        stats.submeshes,
        stats.triangles,
        stats.textures_new,
        stats.textures_reused,
        stats.solid_bodies,
        stats.actors,
        stats.actors_without_body,
        stats.scripted,
        lights.len(),
        atmosphere.key.unwrap_or_default(),
    );

    Ok(Mounted {
        location,
        name,
        collision,
        fixtures,
        reachables,
        lights,
        emitters,
        atmosphere,
        cast,
    })
}

/// La lumière moyenne d'une pièce : son ambiance, plus ce que ses lampes y versent.
///
/// C'est ce sur quoi l'exposition se règle, et il fallait le calculer plutôt que le déduire du
/// ciel. Une cellule close n'a pas de soleil : la formule du dehors n'y voyait que l'ambiance —
/// 0,16 dans le Prospector Saloon — et ouvrait l'exposition à quatre fois et demie celle de midi.
/// Tout ce que les artistes ont peint lumineux débordait alors au blanc : les fenêtres du saloon
/// partaient en nappe, et leur bloom noyait la pièce.
///
/// Une pièce sans lampe reste sombre, ce qui est le comportement voulu : une grotte est une
/// grotte. Ce sont bien les lampes qui font la différence, pas une constante de confort.
fn room_light(atmosphere: &Atmosphere, lights: &[SceneLight]) -> f32 {
    /// Part d'une lampe que reçoit une surface quelconque de la pièce.
    ///
    /// Le même raisonnement que pour le soleil dehors, et la même valeur : une lampe n'éclaire ni
    /// tout ce qui est loin d'elle, ni ce qui lui tourne le dos.
    const LAMP_SHARE: f32 = 0.4;

    let luminance = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let ambient = luminance(atmosphere.ambient);
    if lights.is_empty() {
        return ambient;
    }
    // La moyenne, et non la somme : vingt lampes réparties dans une salle n'éclairent pas un point
    // vingt fois plus qu'une seule. Ce qu'on cherche est le niveau d'un endroit éclairé de la
    // pièce, pas le flux total qu'elle contient.
    // La couleur porte déjà le multiplicateur d'intensité du record (`FNAM`).
    let lamps: f32 = lights.iter().map(|light| luminance(light.color)).sum();
    ambient + lamps / lights.len() as f32 * LAMP_SHARE
}

/// Ce que toute référence apporte, qu'elle porte un corps ou un meuble : son script, ce qu'on peut
/// en faire, la lumière qu'elle émet et le son qu'elle fait.
fn collect(
    contents: &esm::EsmContents,
    machine: &mut script::Machine,
    reference: &esm::Reference,
    reachables: &mut Reachables,
    lights: &mut Vec<SceneLight>,
    emitters: &mut Vec<Emitter>,
    stats: &mut MountStats,
) {
    if let Some(&script) = contents.object_scripts.get(&reference.base_id) {
        machine.place(reference, script);
        stats.scripted += 1;
    }

    if let Some(item) = world::activatable(contents, reference) {
        reachables.add(item);
    }

    if let Some(light) = contents.lights.get(&reference.base_id) {
        lights.push(scene_light(light, reference));
    }

    let emitted = contents
        .sounds
        .contains_key(&reference.base_id)
        .then_some(reference.base_id)
        .or_else(|| {
            contents.object_sounds.get(&reference.base_id).map(|s| s.looping).filter(|&s| s != 0)
        });
    if let Some(sound) = emitted {
        emitters.push(Emitter { sound, position: reference.position });
    }
}
