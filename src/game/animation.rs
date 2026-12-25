//! Mettre un personnage en mouvement : jouer une séquence sur un squelette, et faire suivre la
//! peau.
//!
//! Trois fichiers séparés se rencontrent ici, et aucun ne cite les autres :
//!
//! - le **squelette** (`skeleton.nif`) donne des noms d'os et leur pose de repos ;
//! - les **maillages** (corps, tête, vêtements) portent, sommet par sommet, les noms des os qui
//!   les tirent et leur poids ;
//! - les **animations** (`.kf`) disent ce que chaque os fait au fil du temps, toujours par nom.
//!
//! Le nom d'os est donc la seule monnaie d'échange, et c'est ce qui permet à une même animation de
//! marche de servir à tous les habitants de la Mojave quels que soient leurs vêtements.

use crate::formats::nif::{
    Animation, NifTransform, SkinBinding, Skeleton, BONES_PER_VERTEX,
};

/// Suffixe du nœud « sans accumulation », la racine visible d'un personnage animé.
///
/// Le squelette et les animations ne rangent pas la hauteur des hanches au même endroit : dans
/// `skeleton.nif` c'est `Bip01` qui porte les soixante-huit unités du bassin, dans un `.kf` c'est
/// `Bip01 NonAccum`. Composer les deux met le personnage à deux fois sa taille, flottant au-dessus
/// du sol — ce qui est exactement ce qu'on obtient en traitant cette piste comme les autres.
///
/// La raison de ce doublon est le déplacement : `Bip01` est le nœud dans lequel le moteur d'origine
/// écrit la progression du personnage dans le monde, `Bip01 NonAccum` celui où l'animation dit la
/// pose sur place. La pose de repos du premier n'est donc pas une pose, c'est un échafaudage.
const NON_ACCUMULATED: &str = "nonaccum";

/// Pose locale de chaque os à un instant donné.
///
/// Un os que la séquence ne mentionne pas garde sa pose de repos : les animations du jeu ne
/// pilotent que les membres qui bougent, et laisser les autres à l'identité désarticulerait le
/// personnage.
pub fn local_pose(skeleton: &Skeleton, animation: &Animation, time: f32) -> Vec<NifTransform> {
    let mut pose: Vec<NifTransform> = skeleton.bones.iter().map(|b| b.rest).collect();
    let accumulation = accumulation_node(skeleton);

    for track in &animation.tracks {
        let Some(bone) = skeleton.find(&track.bone) else { continue };
        // Ce nœud-là ne dit pas une pose : il dit de combien le personnage avance dans le monde
        // pendant la séquence — cent deux unités sur les 1,2 s d'un cycle de marche. C'est le
        // moteur qui fait ce déplacement, en déplaçant le personnage ; l'appliquer aussi ici le
        // ferait glisser en avant puis revenir d'un bond à chaque boucle.
        if Some(bone) == accumulation {
            continue;
        }
        let rest = skeleton.bones[bone].rest;

        // La rotation arrive en quaternion, la translation et l'échelle en clair. Chaque canal
        // manquant reprend celui du repos : une piste ne dit souvent que la rotation, et
        // remplacer la translation par un zéro replierait l'os sur son parent.
        let rotation = track.rotation.sample(time);
        let translation = track.translation.sample(time).unwrap_or(rest.translation);
        let scale = track.scale.sample(time).map_or(rest.scale, |s| s[0]);

        let mut posed = match rotation {
            Some(q) => NifTransform::from_quaternion(q, translation, scale),
            None => NifTransform { translation, scale, ..rest },
        };

        // Cette piste-là donne une position de hanches absolue : on retire donc au nœud
        // d'accumulation sa translation de repos, qui dirait la même chose une seconde fois.
        // Son **orientation**, elle, reste — c'est elle qui met le personnage face au monde, et
        // la retirer aussi le fait pivoter d'un quart de tour sur place.
        //
        // Sauf quand la piste donne elle-même une rotation : elle contient alors déjà ce quart de
        // tour. Mesuré sur les déplacements du jeu : `mtforward` ne dit rien de l'orientation du
        // bassin, mais `male\mtbackward` lui donne exactement le quart de tour de repos de `Bip01`
        // (0,71 ; 0 ; 0 ; 0,71), et `mtfastforward` ce quart de tour plus le penché de la course.
        // Les composer le faisait courir et reculer de profil.
        if track.bone.to_lowercase().ends_with(NON_ACCUMULATED) {
            if let Some(parent) = skeleton.bones[bone].parent {
                let rest = skeleton.bones[parent].rest;
                let facing = NifTransform { translation: [0.0; 3], ..rest };
                let world = match rotation {
                    None => NifTransform::combine(&facing, &posed),
                    Some(_) => NifTransform {
                        translation: facing.apply_point(posed.translation),
                        ..posed
                    },
                };
                posed = NifTransform::combine(&rest.inverse(), &world);
            }
        }
        pose[bone] = posed;
    }
    pose
}

/// Pose sur `pose` ce qu'une séquence dit des nœuds qu'elle nomme, à l'instant donné, et laisse
/// les autres tels quels.
///
/// C'est le comportement du `NiControllerManager` d'une machine : une séquence ne pilote que ses
/// pièces, et celles qu'elle ne cite pas gardent la position où la séquence précédente les a
/// laissées. Le testeur de VIGUEUR en dépend — chacune de ses seize séquences ne fait tourner
/// que les deux pages qu'elle relie, soit 65 des 229 cartes.
pub fn overlay(pose: &mut [NifTransform], skeleton: &Skeleton, animation: &Animation, time: f32) {
    for track in &animation.tracks {
        let Some(bone) = skeleton.find(&track.bone) else { continue };
        let Some(current) = pose.get(bone).copied() else { continue };
        let translation = track.translation.sample(time).unwrap_or(current.translation);
        let scale = track.scale.sample(time).map_or(current.scale, |s| s[0]);
        pose[bone] = match track.rotation.sample(time) {
            Some(q) => NifTransform::from_quaternion(q, translation, scale),
            None => NifTransform { translation, scale, ..current },
        };
    }
}

/// Le nœud d'accumulation du squelette : celui qui porte le nœud « sans accumulation ».
///
/// C'est là que le moteur d'origine écrit la progression du personnage dans le monde. Le
/// reconnaître à son enfant plutôt qu'à son nom évite de coder en dur « Bip01 », qui n'est la
/// convention que des humanoïdes.
pub fn accumulation_node(skeleton: &Skeleton) -> Option<usize> {
    skeleton
        .bones
        .iter()
        .position(|bone| bone.name.to_lowercase().ends_with(NON_ACCUMULATED))
        .and_then(|child| skeleton.bones[child].parent)
}

/// De combien une séquence fait avancer le personnage, du début à la fin, en unités.
///
/// C'est la seule façon de faire marcher quelqu'un sans que ses pieds patinent : plutôt que de
/// choisir une vitesse et d'espérer qu'elle tombe juste, on lit celle que l'animation impose.
/// Mesuré sur le jeu : 102,3 unités par cycle de 1,2 s pour la marche d'un homme, soit 85 u/s ;
/// 283,1 unités par cycle de 0,8 s pour la course, soit 354 u/s.
pub fn stride(skeleton: &Skeleton, animation: &Animation) -> f32 {
    let Some(bone) = accumulation_node(skeleton) else { return 0.0 };
    let name = &skeleton.bones[bone].name;
    let Some(track) = animation.tracks.iter().find(|t| t.bone.eq_ignore_ascii_case(name)) else {
        return 0.0;
    };
    let (Some(from), Some(to)) =
        (track.translation.sample(animation.start), track.translation.sample(animation.stop))
    else {
        return 0.0;
    };
    // Au sol seulement : la composante verticale du nœud d'accumulation est le balancement du
    // bassin, pas un déplacement.
    ((to[0] - from[0]).powi(2) + (to[1] - from[1]).powi(2)).sqrt()
}

/// Mélange deux poses locales, `weight` allant de 0 (la première) à 1 (la seconde).
///
/// Les rotations passent par leurs quaternions : la moyenne terme à terme de deux matrices n'est
/// pas une rotation, et donnerait un personnage aplati au milieu du fondu. Les deux quaternions
/// sont remis du même côté avant la moyenne, sans quoi un membre ferait le tour par l'autre
/// chemin pour aller d'une pose à sa presque-jumelle.
pub fn blend(from: &[NifTransform], to: &[NifTransform], weight: f32) -> Vec<NifTransform> {
    let weight = weight.clamp(0.0, 1.0);
    from.iter()
        .zip(to)
        .map(|(a, b)| {
            let first = a.to_quaternion();
            let mut second = b.to_quaternion();
            if first.iter().zip(second).map(|(x, y)| x * y).sum::<f32>() < 0.0 {
                second = second.map(|c| -c);
            }
            let mixed: [f32; 4] =
                std::array::from_fn(|c| first[c] * (1.0 - weight) + second[c] * weight);
            NifTransform::from_quaternion(
                mixed,
                std::array::from_fn(|c| {
                    a.translation[c] * (1.0 - weight) + b.translation[c] * weight
                }),
                a.scale * (1.0 - weight) + b.scale * weight,
            )
        })
        .collect()
}

/// Les matrices que la peau d'une forme doit subir, une par os qu'elle cite.
///
/// Composer d'abord et déformer ensuite n'est pas une coquetterie : un torse compte deux mille
/// sommets pour une vingtaine d'os, donc cette table se calcule cent fois moins souvent que la
/// déformation qu'elle sert.
pub fn palette(skin: &SkinBinding, skeleton: &Skeleton, world: &[NifTransform]) -> Vec<NifTransform> {
    skin.bones
        .iter()
        .zip(&skin.inverse_bind)
        .map(|(name, inverse_bind)| match skeleton.find(name).and_then(|b| world.get(b)) {
            Some(pose) => NifTransform::combine(pose, inverse_bind),
            // Un os inconnu du squelette laisse ses sommets où ils sont plutôt que de les
            // envoyer à l'origine. Aucun maillage du jeu de base n'est dans ce cas.
            None => NifTransform::identity(),
        })
        .collect()
}

/// Déforme une forme habillée selon une palette d'os, en écrivant dans `positions` et `normals`.
///
/// Les tableaux de sortie sont fournis par l'appelant : sur un personnage animé image par image,
/// c'est ce qui évite deux allocations par forme et par image. Les tableaux d'entrée sont donnés
/// à plat plutôt qu'à travers un `NifSubMesh` pour la même raison — la scène animée garde les
/// sommets de repos sans le reste du fichier, dont elle n'a plus besoin une fois chargée.
pub fn deform(
    rest_positions: &[[f32; 3]],
    rest_normals: &[[f32; 3]],
    skin: &SkinBinding,
    palette: &[NifTransform],
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
) {
    positions.clear();
    normals.clear();
    positions.reserve(rest_positions.len());
    normals.reserve(rest_normals.len());

    let has_normals = !rest_normals.is_empty();
    deform_each(rest_positions, rest_normals, skin, palette, |_, moved, turned| {
        positions.push(moved);
        if has_normals {
            normals.push(turned);
        }
    });
}

/// Même déformation, mais rendue sommet par sommet à l'appelant.
///
/// C'est ce qui permet à la scène animée d'écrire directement dans le tampon qu'elle téléverse :
/// passer par deux tableaux intermédiaires puis les recopier faisait quatre parcours du maillage
/// là où il en faut deux, et la déformation est le poste dominant de son temps par image.
pub fn deform_each(
    rest_positions: &[[f32; 3]],
    rest_normals: &[[f32; 3]],
    skin: &SkinBinding,
    palette: &[NifTransform],
    mut write: impl FnMut(usize, [f32; 3], [f32; 3]),
) {
    for (vertex, rest) in rest_positions.iter().enumerate() {
        let bones = skin.bone_of[vertex];
        let weights = skin.weight_of[vertex];
        let normal = rest_normals.get(vertex);

        let mut moved = [0.0f32; 3];
        let mut turned = [0.0f32; 3];
        for slot in 0..BONES_PER_VERTEX {
            let weight = weights[slot];
            if weight <= 0.0 {
                continue;
            }
            let Some(bone) = palette.get(bones[slot] as usize) else { continue };
            let point = bone.apply_point(*rest);
            for a in 0..3 {
                moved[a] += point[a] * weight;
            }
            if let Some(normal) = normal {
                let turn = bone.apply_normal(*normal);
                for a in 0..3 {
                    turned[a] += turn[a] * weight;
                }
            }
        }
        let length = turned.iter().map(|v| v * v).sum::<f32>().sqrt();
        let turned = match length > 1e-6 {
            true => turned.map(|v| v / length),
            false => [0.0, 0.0, 1.0],
        };
        write(vertex, moved, turned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::nif::{Bone, Curve, BoneTrack};

    /// Un squelette à deux os : une racine, et un bras d'une unité de long au-dessus d'elle.
    fn two_bones() -> Skeleton {
        Skeleton {
            bones: vec![
                Bone {
                    name: "racine".into(),
                    parent: None,
                    rest: NifTransform::identity(),
                },
                Bone {
                    name: "bras".into(),
                    parent: Some(0),
                    rest: NifTransform { translation: [0.0, 0.0, 1.0], ..NifTransform::identity() },
                },
            ],
        }
    }

    /// Une forme de repos : ses positions, puis ses normales.
    type Shape = (Vec<[f32; 3]>, Vec<[f32; 3]>);

    /// Un habillage d'un seul sommet, tenu entièrement par le second os.
    fn one_vertex_skin(skeleton: &Skeleton) -> (Shape, SkinBinding) {
        let rest = skeleton.rest_pose();
        let sub = (vec![[0.0, 0.0, 2.0]], vec![[0.0, 0.0, 1.0]]);
        let skin = SkinBinding {
            bones: vec!["bras".into()],
            inverse_bind: vec![rest[1].inverse()],
            bone_of: vec![[0; BONES_PER_VERTEX]],
            weight_of: vec![[1.0, 0.0, 0.0, 0.0]],
        };
        (sub, skin)
    }

    #[test]
    fn une_pose_de_repos_ne_deplace_personne() {
        let skeleton = two_bones();
        let (sub, skin) = one_vertex_skin(&skeleton);
        let world = skeleton.rest_pose();

        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let palette = palette(&skin, &skeleton, &world);
        deform(&sub.0, &sub.1, &skin, &palette, &mut positions, &mut normals);

        for a in 0..3 {
            assert!((positions[0][a] - sub.0[0][a]).abs() < 1e-4, "{positions:?}");
        }
    }

    #[test]
    fn un_os_qui_tourne_emporte_sa_peau() {
        let skeleton = two_bones();
        let (sub, skin) = one_vertex_skin(&skeleton);

        // Un quart de tour du bras autour de X : le sommet, une unité au-dessus de l'attache,
        // doit basculer vers -Y sans changer de distance à l'os.
        let quarter = (std::f32::consts::FRAC_PI_4).sin_cos();
        let animation = Animation { fades: Vec::new(),
            name: "essai".into(),
            start: 0.0,
            stop: 1.0,
            text_keys: Vec::new(),
            tracks: vec![BoneTrack {
                bone: "bras".into(),
                rotation: Curve::Fixed([quarter.1, quarter.0, 0.0, 0.0]),
                ..Default::default()
            }],
        };

        let world = skeleton.to_world(&local_pose(&skeleton, &animation, 0.0));
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let palette = palette(&skin, &skeleton, &world);
        deform(&sub.0, &sub.1, &skin, &palette, &mut positions, &mut normals);

        let moved = positions[0];
        assert!((moved[0]).abs() < 1e-4, "{moved:?}");
        assert!((moved[1] + 1.0).abs() < 1e-4, "{moved:?}");
        assert!((moved[2] - 1.0).abs() < 1e-4, "{moved:?}");
    }

    #[test]
    fn un_os_muet_laisse_le_squelette_au_repos() {
        let skeleton = two_bones();
        let animation = Animation { fades: Vec::new(),
            name: "vide".into(),
            start: 0.0,
            stop: 1.0,
            text_keys: Vec::new(),
            tracks: vec![BoneTrack { bone: "inconnu".into(), ..Default::default() }],
        };

        let pose = local_pose(&skeleton, &animation, 0.5);
        for (bone, posed) in skeleton.bones.iter().zip(&pose) {
            for a in 0..3 {
                assert!((posed.translation[a] - bone.rest.translation[a]).abs() < 1e-6);
            }
        }
    }

    /// Un squelette bâti comme ceux du jeu : une racine, le nœud d'accumulation, son jumeau
    /// « sans accumulation », et un membre.
    fn walking_skeleton() -> Skeleton {
        let plain = |name: &str, parent: Option<usize>, z: f32| Bone {
            name: name.into(),
            parent,
            rest: NifTransform { translation: [0.0, 0.0, z], ..NifTransform::identity() },
        };
        Skeleton {
            bones: vec![
                plain("Scene Root", None, 0.0),
                plain("Bip01", Some(0), 0.0),
                plain("Bip01 NonAccum", Some(1), 60.0),
                plain("Bip01 Pelvis", Some(2), 5.0),
            ],
        }
    }

    /// Un cycle de marche, avec sa progression sur le nœud d'accumulation.
    fn forward_clip(distance: f32, duration: f32) -> Animation {
        Animation { fades: Vec::new(),
            name: "Forward".into(),
            start: 0.0,
            stop: duration,
            text_keys: Vec::new(),
            tracks: vec![BoneTrack {
                bone: "Bip01".into(),
                translation: Curve::Keys(vec![(0.0, [0.0; 3]), (duration, [0.0, distance, 0.0])]),
                ..Default::default()
            }],
        }
    }

    /// Le pas se lit sur l'animation, il ne se choisit pas : c'est ce qui empêche les pieds de
    /// patiner. Le jeu donne 102,3 unités par cycle de 1,2 s pour la marche d'un homme.
    #[test]
    fn le_pas_se_mesure_sur_le_noeud_d_accumulation() {
        let skeleton = walking_skeleton();
        assert_eq!(stride(&skeleton, &forward_clip(102.3, 1.2)), 102.3);

        // Une séquence sur place — le repos — n'avance de rien.
        let idle = Animation { name: "Idle".into(), start: 0.0, stop: 4.0, tracks: Vec::new(), ..Default::default() };
        assert_eq!(stride(&skeleton, &idle), 0.0);
    }

    /// Ce déplacement-là, c'est le moteur qui le fait en déplaçant le personnage : l'appliquer
    /// aussi à la pose le ferait glisser en avant puis revenir d'un bond à chaque boucle.
    #[test]
    fn la_progression_du_cycle_ne_deplace_pas_la_pose() {
        let skeleton = walking_skeleton();
        let clip = forward_clip(102.3, 1.2);

        for time in [0.0, 0.6, 1.2] {
            let world = skeleton.to_world(&local_pose(&skeleton, &clip, time));
            let hips = world[skeleton.find("Bip01 NonAccum").unwrap()].translation;
            assert!(hips[1].abs() < 1e-4, "à {time}s, le bassin a avancé de {} : {hips:?}", hips[1]);
        }
    }

    /// Mélanger deux poses ne se fait pas terme à terme sur les matrices : la moyenne de deux
    /// rotations n'en est pas une, et le personnage se retrouverait aplati au milieu du fondu.
    #[test]
    fn un_melange_a_mi_chemin_reste_une_rotation() {
        let quarter = std::f32::consts::FRAC_PI_4.sin_cos();
        let upright = vec![NifTransform::identity()];
        let turned = vec![NifTransform::from_quaternion(
            [quarter.1, 0.0, 0.0, quarter.0],
            [0.0, 0.0, 10.0],
            1.0,
        )];

        let half = blend(&upright, &turned, 0.5);
        // La moitié d'un quart de tour autour de Z — un huitième — et la translation à mi-chemin.
        let moved = half[0].apply_point([1.0, 0.0, 0.0]);
        let eighth = std::f32::consts::FRAC_PI_4;
        assert!((moved[0] - eighth.cos()).abs() < 1e-4, "{moved:?}");
        assert!((moved[1] - eighth.sin()).abs() < 1e-4, "{moved:?}");
        assert!((half[0].translation[2] - 5.0).abs() < 1e-4, "{:?}", half[0].translation);

        // Et les deux bouts du fondu rendent exactement les deux poses.
        assert!((blend(&upright, &turned, 0.0)[0].translation[2]).abs() < 1e-6);
        assert!((blend(&upright, &turned, 1.0)[0].translation[2] - 10.0).abs() < 1e-6);
    }
}
