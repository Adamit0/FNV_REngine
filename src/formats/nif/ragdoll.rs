//! La poupée de chiffon d'un squelette : les corps rigides et les articulations que le jeu a
//! dessinés pour elle.
//!
//! `characters\_male\skeleton.nif` porte dix-huit `bhkRigidBody`, un par os qui compte, chacun avec
//! sa capsule, sa masse et son inertie, et dix-sept articulations : huit charnières (genou, cheville,
//! coude et poignet de chaque côté) et neuf rotules. Les squelettes de créature du jeu sont faits des
//! mêmes blocs, à trois exceptions près (`nvfestus`, `braintank` et l'ordinateur du Lucky 38), qui
//! n'ont aucun corps.
//!
//! **Tout se recoupe.** L'articulation donne son point d'attache dans le repère des deux corps
//! qu'elle relie ; ramenés au monde par la pose de repos, les deux tombent au même endroit à moins de
//! 0,2 unité près, sauf aux coudes et aux poignets (2 unités). Et les 278 cadavres humains que le
//! plugin pose déjà tombés (`XRGD`) disent comment lire les butées, parce qu'ils les respectent
//! toutes : genou de -51 à 87° pour [-50, 87], cheville de -35 à 5° pour [-34, 4], colonne penchée
//! de 18° au plus pour 18, tête tournée de ±41° pour 40.
//!
//! Longueurs en unités du jeu, repères ramenés à celui de l'**os** : certains corps
//! (`bhkRigidBodyT`) ont une transformation à eux, que la lecture défait.

use super::{Cursor, HAVOK_SCALE, NifError, NifTransform, index_blocks, parse_header, quaternion_matrix, skeleton_of};

/// Un segment épais, dans le repère de l'os.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Capsule {
    pub ends: [[f32; 3]; 2],
    pub radius: f32,
}

/// Le corps d'un os.
#[derive(Debug, Clone, PartialEq)]
pub struct Limb {
    /// Rang de l'os dans le squelette du même fichier.
    pub bone: usize,
    pub mass: f32,
    /// Diagonale du tenseur d'inertie, dans le repère de l'os, en masse × unités².
    pub inertia: [f32; 3],
    /// Son centre de masse.
    pub center: [f32; 3],
    pub friction: f32,
    pub capsules: Vec<Capsule>,
}

/// Ce qu'une articulation laisse faire. Angles en radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hinge {
    /// Elle plie autour d'un seul axe : `axis` dans le repère de l'enfant puis du parent, et
    /// l'angle se lit de `from` (parent) à `to` (enfant).
    Limited { axis: [[f32; 3]; 2], to: [f32; 3], from: [f32; 3], range: [f32; 2] },
    /// Une rotule : l'axe de l'os ne s'écarte pas de plus de `cone` de celui du parent, reste entre
    /// deux hauteurs du plan de normale `plane`, et ne tourne sur lui-même que de `twist`.
    Ball { twist_axis: [[f32; 3]; 2], plane: [[f32; 3]; 2], cone: f32, flat: [f32; 2], twist: [f32; 2] },
    /// Ce que la lecture ne sait pas tenir (deux glissières du Protectron) : un point d'attache.
    Free,
}

/// Une articulation entre deux corps, désignés par leur rang dans [`Ragdoll::limbs`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Joint {
    pub child: usize,
    pub parent: usize,
    /// Le point commun, dans le repère de l'os de l'enfant puis dans celui du parent.
    pub pivot: [[f32; 3]; 2],
    pub hinge: Hinge,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ragdoll {
    /// Dans l'ordre du fichier, qui est aussi celui des poses de cadavre du plugin.
    pub limbs: Vec<Limb>,
    pub joints: Vec<Joint>,
}

/// Les quatre vecteurs d'un corps dans une articulation, puis ceux de l'autre : 128 octets.
const FRAMES: usize = 8;

/// Où commencent les champs, en octets depuis le début d'un `bhkRigidBody`. Voir
/// `parse_rigid_body_motion`, qui lit la masse et ce qui la suit au même endroit.
const TRANSFORM: usize = 52;
const INERTIA: usize = 116;
const CENTER: usize = 164;
const MASS: usize = 180;
const FRICTION: usize = 192;
const CONSTRAINTS: usize = 228;

impl Ragdoll {
    /// Lit la poupée d'un squelette. Vide si le fichier n'en a pas.
    pub fn read(bytes: &[u8]) -> Result<Ragdoll, NifError> {
        let mut c = Cursor::new(bytes);
        let header = parse_header(&mut c)?;
        let idx = index_blocks(&mut c, &header);
        let (_, rank) = skeleton_of(&idx, &header);
        let start = |block: usize| header.block_offsets.get(block).copied().ok_or(NifError::UnexpectedEof);

        let mut ragdoll = Ragdoll::default();
        let mut frames: Vec<NifTransform> = Vec::new();
        let mut bodies: Vec<usize> = Vec::new();
        // Dans l'ordre des objets de collision, qui est celui des poses du plugin.
        let mut attached: Vec<(usize, usize)> = idx
            .collision_attachments
            .iter()
            .filter_map(|&(node, object)| Some((usize::try_from(object).ok()?, *rank.get(&node)?)))
            .collect();
        attached.sort_unstable();
        for (object, bone) in attached {
            let Some(body) = idx.collision_bodies.get(&object).and_then(|&b| usize::try_from(b).ok()) else { continue };
            let name = header.block_type(body);
            if name != "bhkRigidBody" && name != "bhkRigidBodyT" {
                continue;
            }
            let at = start(body)?;
            let frame = match name == "bhkRigidBodyT" {
                true => {
                    c.seek(at + TRANSFORM)?;
                    let translation = c.read_vec3()?.map(|v| v * HAVOK_SCALE);
                    c.skip(4)?;
                    let turn = [c.read_f32()?, c.read_f32()?, c.read_f32()?, c.read_f32()?];
                    NifTransform { translation, rotation: quaternion_matrix(turn), scale: 1.0 }
                }
                false => NifTransform::identity(),
            };
            c.seek(at)?;
            let shape = c.read_i32()?;
            // Trois lignes de quatre flottants : la diagonale suffit, le jeu dessine ses corps droits.
            let mut own = [0.0; 3];
            for (axis, value) in own.iter_mut().enumerate() {
                c.seek(at + INERTIA + axis * 20)?;
                *value = c.read_f32()? * HAVOK_SCALE * HAVOK_SCALE;
            }
            let r = &frame.rotation;
            let inertia = std::array::from_fn(|a| (0..3).map(|k| r[a][k] * r[a][k] * own[k]).sum());
            c.seek(at + CENTER)?;
            let center = frame.apply_point(c.read_vec3()?.map(|v| v * HAVOK_SCALE));
            c.seek(at + MASS)?;
            let mass = c.read_f32()?;
            c.seek(at + FRICTION)?;
            let friction = c.read_f32()?;
            let mut capsules = Vec::new();
            read_shape(&mut c, &header, shape, &frame, 0, &mut capsules)?;
            frames.push(frame);
            bodies.push(body);
            ragdoll.limbs.push(Limb { bone, mass, inertia, center, friction, capsules });
        }

        for (limb, &body) in bodies.iter().enumerate() {
            c.seek(start(body)? + CONSTRAINTS)?;
            for constraint in c.read_ref_list()? {
                let Ok(block) = usize::try_from(constraint) else { continue };
                if let Some(joint) = read_joint(&mut c, header.block_type(block), start(block)?, &bodies, &frames)?
                    && joint.child == limb
                {
                    ragdoll.joints.push(joint);
                }
            }
        }
        // De la racine vers les extrémités : une chaîne résolue dans cet ordre se tient mieux.
        let depth = |limb: usize| {
            let (mut at, mut depth) = (limb, 0);
            while let Some(up) = ragdoll.joints.iter().find(|j| j.child == at) {
                (at, depth) = (up.parent, depth + 1);
                if depth > ragdoll.limbs.len() {
                    break;
                }
            }
            depth
        };
        let depths: Vec<usize> = (0..ragdoll.limbs.len()).map(depth).collect();
        ragdoll.joints.sort_by_key(|joint| depths[joint.child]);
        Ok(ragdoll)
    }
}

/// Ramène une forme à des capsules. Une boîte devient celle qui court le long de son plus grand
/// côté : les 40 boîtes du jeu sont des mâchoires, des queues et des ailes.
fn read_shape(
    c: &mut Cursor, header: &super::NifHeader, shape: i32, frame: &NifTransform, depth: usize, out: &mut Vec<Capsule>,
) -> Result<(), NifError> {
    let Some(at) = usize::try_from(shape).ok().and_then(|s| header.block_offsets.get(s)).copied() else { return Ok(()) };
    let point = |v: [f32; 3]| frame.apply_point(v.map(|x| x * HAVOK_SCALE));
    c.seek(at)?;
    match header.block_type(shape as usize) {
        "bhkCapsuleShape" => {
            c.seek(at + 4)?;
            let radius = c.read_f32()? * HAVOK_SCALE;
            c.seek(at + 16)?;
            let first = point(c.read_vec3()?);
            c.seek(at + 32)?;
            let second = point(c.read_vec3()?);
            out.push(Capsule { ends: [first, second], radius });
        }
        "bhkSphereShape" => {
            c.seek(at + 4)?;
            let radius = c.read_f32()? * HAVOK_SCALE;
            out.push(Capsule { ends: [point([0.0; 3]); 2], radius });
        }
        "bhkBoxShape" => {
            c.seek(at + 16)?;
            let half = c.read_vec3()?;
            let long = (0..3).max_by(|&a, &b| half[a].total_cmp(&half[b])).unwrap_or(0);
            let thin = (0..3).filter(|&a| a != long).map(|a| half[a]).fold(f32::INFINITY, f32::min);
            let mut end = [0.0; 3];
            end[long] = (half[long] - thin).max(0.0);
            out.push(Capsule { ends: [point(end), point(end.map(|v| -v))], radius: (thin * HAVOK_SCALE).max(1.0) });
        }
        "bhkListShape" if depth < 4 => {
            for inner in c.read_ref_list()? {
                read_shape(c, header, inner, frame, depth + 1, out)?;
            }
        }
        // La base d'une tourelle : elle ne tombe pas.
        _ => out.push(Capsule { ends: [point([0.0; 3]); 2], radius: HAVOK_SCALE }),
    }
    Ok(())
}

/// Lit une articulation. Une `bhkMalleableConstraint` en enveloppe une autre, dont elle répète
/// l'en-tête avec des références vides.
fn read_joint(
    c: &mut Cursor, name: &str, at: usize, bodies: &[usize], frames: &[NifTransform],
) -> Result<Option<Joint>, NifError> {
    /// Les sortes d'articulation, telles qu'une enveloppe les numérote.
    const LIMITED: u32 = 2;
    const RAGDOLL: u32 = 7;
    c.seek(at + 4)?;
    let entities = [c.read_i32()?, c.read_i32()?];
    let (kind, at) = match name {
        "bhkMalleableConstraint" => {
            c.seek(at + 16)?;
            (c.read_u32()?, at + 36)
        }
        "bhkRagdollConstraint" => (RAGDOLL, at + 16),
        "bhkLimitedHingeConstraint" => (LIMITED, at + 16),
        _ => (u32::MAX, at),
    };
    let find = |entity: i32| bodies.iter().position(|&b| i32::try_from(b) == Ok(entity));
    let (Some(child), Some(parent)) = (find(entities[0]), find(entities[1])) else { return Ok(None) };
    if kind != LIMITED && kind != RAGDOLL {
        // Faute de lire l'attache, c'est l'origine de l'os enfant : elle ne se connaît qu'une fois
        // la pose donnée.
        return Ok(Some(Joint { child, parent, pivot: [[0.0; 3], [f32::NAN; 3]], hinge: Hinge::Free }));
    }
    c.seek(at)?;
    let mut v = [[0.0; 3]; FRAMES];
    for vector in &mut v {
        *vector = c.read_vec3()?;
        c.skip(4)?;
    }
    let turned = |limb: usize, v: [f32; 3]| frames[limb].apply_normal(v);
    let placed = |limb: usize, v: [f32; 3]| frames[limb].apply_point(v.map(|x| x * HAVOK_SCALE));
    let pivot = [placed(child, v[3]), placed(parent, v[7])];
    let hinge = match kind {
        LIMITED => Hinge::Limited {
            axis: [turned(child, v[0]), turned(parent, v[4])],
            to: turned(child, v[1]),
            from: turned(parent, v[5]),
            range: [c.read_f32()?, c.read_f32()?],
        },
        _ => Hinge::Ball {
            twist_axis: [turned(child, v[0]), turned(parent, v[4])],
            plane: [turned(child, v[1]), turned(parent, v[5])],
            cone: c.read_f32()?,
            flat: [c.read_f32()?, c.read_f32()?],
            twist: [c.read_f32()?, c.read_f32()?],
        },
    };
    Ok(Some(Joint { child, parent, pivot, hinge }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::nif;
    use crate::vfs::VirtualFileSystem;

    fn data() -> VirtualFileSystem {
        VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap()
    }

    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn the_human_ragdoll_holds_together_at_rest() {
        let bytes = data().read(r"meshes\characters\_male\skeleton.nif").unwrap();
        let (doll, skeleton) = (Ragdoll::read(&bytes).unwrap(), nif::parse_skeleton(&bytes).unwrap());
        assert_eq!((doll.limbs.len(), doll.joints.len()), (18, 17));
        let rest = skeleton.rest_pose();
        let name = |limb: usize| skeleton.bones[doll.limbs[limb].bone].name.as_str();
        assert_eq!(name(0), "Bip01 NonAccum");
        assert!(doll.joints.iter().all(|j| j.child != 0), "la racine ne pend à rien");
        for joint in &doll.joints {
            let ends = [joint.child, joint.parent].map(|l| rest[doll.limbs[l].bone]);
            let gap: f32 = (0..3)
                .map(|a| (ends[0].apply_point(joint.pivot[0])[a] - ends[1].apply_point(joint.pivot[1])[a]).powi(2))
                .sum::<f32>()
                .sqrt();
            assert!(gap < 2.3, "{} tient à {} à {gap} près", name(joint.child), name(joint.parent));
        }
        let weight: f32 = doll.limbs.iter().map(|l| l.mass).sum();
        assert!((weight - 81.0).abs() < 0.5, "{weight}");
    }

    /// Tous les squelettes du jeu se lisent, et leur poupée est d'un seul tenant.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn every_creature_has_one_connected_ragdoll() {
        let vfs = data();
        let (mut read, mut bare) = (0, Vec::new());
        for path in vfs.find(r"meshes\") {
            if !path.ends_with(r"\skeleton.nif") || !path.contains(r"creatures\") {
                continue;
            }
            let Ok(bytes) = vfs.read(&path) else { continue };
            let doll = Ragdoll::read(&bytes).unwrap_or_else(|e| panic!("{path} : {e}"));
            read += 1;
            if doll.limbs.is_empty() {
                bare.push(path);
                continue;
            }
            let roots = (0..doll.limbs.len()).filter(|&l| doll.joints.iter().all(|j| j.child != l)).count();
            assert_eq!(roots, 1, "{path}");
            assert!(doll.limbs.iter().all(|l| !l.capsules.is_empty() && l.mass >= 0.0), "{path}");
        }
        println!("{read} squelettes, sans poupée : {bare:?}");
        assert!(read >= 44 && bare.len() <= 4, "{read} lus, {bare:?}");
    }
}
