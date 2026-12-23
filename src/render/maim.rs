//! Les corps à qui il manque un membre.
//!
//! Chaque habit du jeu dit, triangle par triangle, quel membre il couvre
//! ([`crate::formats::nif::NifSubMesh::sections`]), et porte de quoi fermer la coupe des deux côtés :
//! un moignon pour le corps, un autre pour le membre. Un corps entamé échange donc ses morceaux contre
//! des copies retaillées, faites une seule fois par morceau et par ensemble de membres perdus.
//!
//! **Une coupe sépare aussi les os.** Les sommets du moignon tiennent encore un peu à l'avant-bras
//! parti, et ceux du bras à la clavicule restée : les laisser suivre étirerait la chair d'un bout à
//! l'autre de la pièce. Chaque morceau reçoit donc son squelette entier, où ce qui est parti reste
//! figé là où il se trouvait au moment de la coupe : c'est ce que [`Cut::extend`] ajoute à la pose.

use std::collections::HashMap;

use super::{Cast, Hold, Part, Rig};
use crate::formats::esm::vats;
use crate::formats::nif::{NifTransform, Skeleton, SkinBinding};
use crate::game::script::Wounds;

type V3 = [f32; 3];

/// Les membres que le jeu sait nommer : de 0, le tronc, à 13, le cerveau.
const KINDS: usize = 14;
/// Les numéros des moignons du membre, puis ceux du corps, et ceux du bout de tronc qui les borde.
const LIMB_CAP: u16 = 100;
const BODY_CAP: u16 = 200;
const EDGE: u16 = 1000;

/// Un membre qui vient d'être perdu sous nos yeux.
#[derive(Debug, Clone, Copy)]
pub struct Tear {
    pub reference: u32,
    pub kind: u8,
    pub burst: bool,
    /// Où est le moignon du corps, et vers où il regarde.
    pub at: V3,
    pub way: V3,
}

/// Une copie retaillée : ce qui la distingue des autres copies du même morceau.
pub(super) type Slice = (usize, u64, Wounds);

/// Ce qu'un corps a perdu.
#[derive(Default)]
pub(super) struct Cut {
    pub(super) wounds: Wounds,
    /// Ce que les scripts en demandaient : un membre que rien ne sait faire tomber a disparu à la place.
    asked: Wounds,
    /// L'os où commence chaque membre.
    roots: [Option<usize>; KINDS],
    /// Pour chaque membre parti, l'os qui le mène et la pose du corps au moment de la coupe.
    lost: Vec<(u8, usize, Vec<NifTransform>)>,
    /// Pour chaque os, le membre parti qui l'emporte, ou 0.
    owners: Vec<u8>,
}

/// Les os qui pendent sous `root`, et lui.
fn below(skeleton: &Skeleton, root: usize) -> Vec<bool> {
    let mut under = vec![false; skeleton.bones.len()];
    for (number, bone) in skeleton.bones.iter().enumerate() {
        under[number] = number == root || bone.parent.is_some_and(|parent| under[parent]);
    }
    under
}

impl Cut {
    fn new(skeleton: &Skeleton, parts: &[vats::Part]) -> Self {
        let mut roots = [None; KINDS];
        for part in parts.iter().filter(|p| usize::from(p.kind) < KINDS) {
            roots[usize::from(part.kind)] = skeleton.find(&part.root);
        }
        Self { roots, ..Default::default() }
    }

    /// Refait la liste de ce qui emporte chaque os. Un parent précède toujours ses enfants.
    fn share_out(&mut self, skeleton: &Skeleton) {
        let mut taken = vec![0u8; skeleton.bones.len()];
        for (kind, root) in self.roots.iter().enumerate().skip(1) {
            if let Some(root) = root.filter(|_| self.wounds.has(kind as u8)) {
                taken[root] = kind as u8;
            }
        }
        for (number, bone) in skeleton.bones.iter().enumerate() {
            if let (0, Some(parent)) = (taken[number], bone.parent) {
                taken[number] = taken[parent];
            }
        }
        self.owners = taken;
    }

    /// Le membre parti qui emporte cet os, ou 0 : il est resté au corps.
    fn owner(&self, bone: usize) -> u8 {
        self.owners.get(bone).copied().unwrap_or(0)
    }

    /// Ce qui portait ce membre.
    fn holder(&self, skeleton: &Skeleton, kind: u8) -> u8 {
        let above = self.roots[usize::from(kind)].and_then(|root| skeleton.bones[root].parent);
        above.map_or(0, |bone| self.owner(bone))
    }

    /// Le rang du squelette de ce morceau dans une pose étendue.
    fn block(&self, owner: u8) -> usize {
        self.lost.iter().position(|(kind, ..)| *kind == owner).map_or(0, |rank| rank + 1)
    }

    /// Ajoute à la pose d'un corps un squelette entier par morceau : voir l'en-tête du module.
    pub(super) fn extend(&self, skeleton: &Skeleton, pose: &mut Vec<NifTransform>) {
        let count = skeleton.bones.len();
        if self.lost.is_empty() || pose.len() <= count || self.owners.len() != count {
            return;
        }
        pose.truncate(count + 1);
        let real: Vec<NifTransform> = pose[..count].to_vec();
        let owners = &self.owners;
        for piece in std::iter::once(None).chain(self.lost.iter().map(Some)) {
            let owner = piece.map_or(0, |(kind, ..)| *kind);
            // Ce qui tient à la fois à ce morceau et à l'os qui le mène.
            let led = piece.map(|(_, lead, _)| below(skeleton, *lead));
            let mine = |bone: usize| owners[bone] == owner && led.as_ref().is_none_or(|led| led[bone]);
            let start = pose.len();
            for bone in 0..count {
                if mine(bone) {
                    pose.push(real[bone]);
                    continue;
                }
                // Un membre parti se fige sur ce qui le portait ; le corps, sur le membre.
                let gone = self.lost.iter().find(|(kind, ..)| *kind == owners[bone] && *kind != owner);
                let above = gone.and_then(|(kind, ..)| skeleton.bones[self.roots[usize::from(*kind)]?].parent);
                let (anchor, frozen) = match (gone, piece) {
                    (Some((_, _, frozen)), _) if above.is_some_and(|b| owners[b] == owner) => (above, frozen),
                    (_, Some((_, lead, frozen))) => (Some(*lead), frozen),
                    (Some((_, _, frozen)), None) => (Some(0), frozen),
                    (None, None) => {
                        pose.push(real[bone]);
                        continue;
                    }
                };
                let anchor = anchor.unwrap_or(0);
                // L'ancre elle-même peut être figée, sur un corps deux fois coupé : elle est déjà faite.
                let held = if anchor < bone { pose[start + anchor] } else { real[anchor] };
                let about = NifTransform::combine(&held, &frozen[anchor].inverse());
                pose.push(NifTransform::combine(&about, &frozen[bone]));
            }
        }
    }

    /// Le morceau de corps `source`, une fois ce corps coupé. `None` : il n'en reste rien à voir.
    fn slice(&self, skeleton: &Skeleton, source: &Part) -> Option<Hold2> {
        let skin = match &source.hold {
            Hold::Skin(skin) => skin,
            Hold::Bone(bone) | Hold::Rigid(bone) => {
                let owner = skeleton.bones.get(*bone).map_or(0, |_| self.owner(*bone));
                return (!self.wounds.lost(owner)).then_some(Hold2::Whole);
            }
            Hold::Cut(..) => return None,
        };
        let bones: Vec<Option<usize>> = skin.bones.iter().map(|name| skeleton.find(name)).collect();
        let strongest = |vertex: usize| {
            let (of, weight) = (skin.bone_of.get(vertex)?, skin.weight_of.get(vertex)?);
            let best = (0..of.len()).max_by(|&a, &b| weight[a].total_cmp(&weight[b]))?;
            bones.get(usize::from(of[best])).copied().flatten()
        };
        // Un triangle dont le fichier ne dit rien suit l'os qui tire le plus sur lui.
        let by_bone = |t: &[u32]| strongest(t[0] as usize).map_or(0, |bone| self.owner(bone));
        let named = |section: u16| (usize::from(section) < KINDS).then_some(section as u8);
        let owner_of = |section: Option<u16>, t: &[u32]| -> Option<u8> {
            let owner = match section {
                Some(s) if source.cap => match (s / LIMB_CAP, named(s % LIMB_CAP)) {
                    (1, Some(kind)) if self.wounds.has(kind) => kind,
                    (2, Some(kind)) if self.wounds.has(kind) => self.holder(skeleton, kind),
                    _ => return None,
                },
                Some(s) if s >= EDGE => match named(s / EDGE).filter(|&k| self.roots[usize::from(k)].is_some()) {
                    Some(kind) => self.holder(skeleton, kind),
                    None => by_bone(t),
                },
                Some(s) => match named(s) {
                    Some(kind) if self.wounds.has(kind) => kind,
                    Some(kind) => match self.roots[usize::from(kind)] {
                        Some(root) => self.owner(root),
                        None => by_bone(t),
                    },
                    None => by_bone(t),
                },
                None if source.cap => return None,
                None => by_bone(t),
            };
            (!self.wounds.lost(owner)).then_some(owner)
        };

        let mut cut = Sliced::default();
        let mut vertex_of: HashMap<(u32, u8), u32> = HashMap::new();
        let mut bone_of: HashMap<(u8, u8), u8> = HashMap::new();
        let mut binding = SkinBinding { bones: Vec::new(), inverse_bind: Vec::new(), bone_of: Vec::new(), weight_of: Vec::new() };
        for (rank, t) in source.indices.chunks_exact(3).enumerate() {
            let Some(owner) = owner_of(source.sections.get(rank).copied(), t) else { continue };
            for &old in t {
                let new = *vertex_of.entry((old, owner)).or_insert_with(|| {
                    let from = old as usize;
                    let (of, weight) = (skin.bone_of[from], skin.weight_of[from]);
                    let slots = std::array::from_fn(|k| {
                        if weight[k] <= 0.0 {
                            return 0;
                        }
                        *bone_of.entry((of[k], owner)).or_insert_with(|| {
                            let bone = usize::from(of[k]);
                            binding.bones.push(skin.bones[bone].clone());
                            binding.inverse_bind.push(skin.inverse_bind[bone]);
                            let block = (skeleton.bones.len() + 1) + self.block(owner) * skeleton.bones.len();
                            cut.ranks.push(bones[bone].map_or(usize::MAX, |b| block + b));
                            // 255 os au plus : un corps en a une vingtaine par forme, et sept morceaux.
                            (binding.bones.len() - 1).min(255) as u8
                        })
                    });
                    binding.bone_of.push(slots);
                    binding.weight_of.push(weight);
                    cut.from.push(old);
                    cut.from.len() as u32 - 1
                });
                cut.indices.push(new);
            }
        }
        if cut.indices.is_empty() {
            return None;
        }
        cut.skin = Some(binding);
        Some(Hold2::Sliced(cut))
    }
}

/// Ce que devient un morceau.
enum Hold2 {
    /// Rien n'y change.
    Whole,
    Sliced(Sliced),
}

#[derive(Default)]
struct Sliced {
    /// Le sommet d'origine de chacun.
    from: Vec<u32>,
    indices: Vec<u32>,
    skin: Option<SkinBinding>,
    /// Le rang de chaque os dans la pose étendue.
    ranks: Vec<usize>,
}

impl Sliced {
    /// La copie retaillée. `bare` : rien ne ferme la coupe, on verra donc l'intérieur.
    fn part(self, source: &Part, bare: bool) -> Option<Part> {
        let pick = |list: &[V3]| self.from.iter().map(|&v| list.get(v as usize).copied().unwrap_or([0.0, 0.0, 1.0])).collect();
        Some(Part {
            rig: source.rig,
            positions: pick(&source.positions),
            normals: pick(&source.normals),
            vertices: self.from.iter().map(|&v| source.vertices[v as usize]).collect(),
            indices: self.indices,
            hold: Hold::Cut(self.skin?, self.ranks),
            texture: source.texture.clone(),
            two_sided: source.two_sided || bare,
            alpha_threshold: source.alpha_threshold,
            flags: source.flags,
            bare: source.bare,
            opacity: source.opacity,
            emissive: source.emissive,
            sections: Vec::new(),
            cap: source.cap,
        })
    }
}

impl Cast {
    /// Coupe ce que les scripts disent coupé. `maimed` : les morts entamés d'ici, et de quoi est fait
    /// leur corps.
    pub(super) fn carve(&mut self, maimed: &[(u32, Wounds, &[vats::Part])]) {
        for &(reference, wounds, parts) in maimed {
            let Some(person) = self.resident(reference) else { continue };
            let Some(corpse) = self.morgue.corpses.get(&person) else { continue };
            if corpse.cut.asked == wounds {
                continue;
            }
            // Frais : on l'a vu tomber, et sa pose d'avant est encore là.
            let fresh = !corpse.unseen;
            let rig = self.rigs.list[self.outfits[self.crowd.people()[person].body].rig].clone();
            let count = rig.skeleton.bones.len();
            let frozen: Vec<NifTransform> = match self.morgue.last.pose(person).filter(|pose| pose.len() >= count) {
                Some(pose) if corpse.pose.is_empty() => pose[..count].to_vec(),
                _ if corpse.pose.len() >= count => corpse.pose[..count].to_vec(),
                _ => rig.rest.clone(),
            };
            let place = self.morgue.last.placed(person).copied();
            let Some(corpse) = self.morgue.corpses.get_mut(&person) else { continue };
            let old = corpse.cut.asked;
            if old == Wounds::default() {
                corpse.cut = Cut::new(&rig.skeleton, parts);
            }
            let mut tears = Vec::new();
            for kind in 0..KINDS as u8 {
                let news = wounds.has(kind) && (!old.has(kind) || wounds.lost(kind) != old.lost(kind));
                if !news {
                    continue;
                }
                let burst = wounds.lost(kind);
                let root = corpse.cut.roots[usize::from(kind)];
                // Le tronc n'est arraché de rien : il éclate, ou les membres le quittent.
                let above = root.and_then(|root| rig.skeleton.bones[root].parent);
                let (at, way) = match (root.map(|r| frozen[r].translation), above.map(|a| frozen[a].translation)) {
                    (Some(at), Some(from)) if kind != 0 => (at, unit(std::array::from_fn(|k| at[k] - from[k]))),
                    (Some(at), _) => (at, [0.0, 0.0, 1.0]),
                    _ => continue,
                };
                let (at, way) = match &place {
                    Some(placed) => (placed.apply_point(at), unit(placed.apply_normal(way))),
                    None => (at, way),
                };
                if kind != 0 {
                    let Some(root) = root else { continue };
                    let kick = std::array::from_fn(|k| way[k] * KICK + if k == 2 { KICK * 0.5 } else { 0.0 });
                    let lead = corpse.doll.sever(&rig.skeleton, root, fresh.then_some(kick), !burst);
                    // Rien n'y pend que la chute sache mener : il disparaît, faute de pouvoir tomber.
                    let burst = burst || lead.is_none();
                    corpse.cut.wounds.lose(kind, burst);
                    if !corpse.cut.lost.iter().any(|(known, ..)| *known == kind) {
                        corpse.cut.lost.push((kind, lead.unwrap_or(root), frozen.clone()));
                    }
                } else {
                    corpse.cut.wounds.lose(0, burst);
                }
                if fresh && place.is_some() {
                    tears.push(Tear { reference, kind, burst, at, way });
                }
            }
            corpse.cut.asked = wounds;
            corpse.cut.share_out(&rig.skeleton);
            corpse.drawn = 0;
            self.tears.extend(tears);
            self.dirty = true;
        }
    }

    /// Les morceaux à dessiner pour cet habitant : les siens, retaillés s'il lui manque un membre.
    pub(super) fn carved(&mut self, person: usize, pieces: Vec<usize>, outfit: usize) -> Vec<usize> {
        let Some(corpse) = self.morgue.corpses.get(&person).filter(|c| !c.unseen && !c.cut.lost.is_empty() || c.cut.wounds.lost(0)) else {
            return pieces;
        };
        let rig = &self.rigs.list[self.outfits[outfit].rig];
        let caps = self.outfits[outfit].caps.clone();
        let bare = caps.is_empty();
        let mut out = Vec::with_capacity(pieces.len() + caps.len());
        for part in pieces.into_iter().chain(caps) {
            // L'ordre des coupes décide des rangs de la pose : il fait partie de la clé.
            let order = corpse.cut.lost.iter().fold(0u64, |key, (kind, ..)| key * 16 + u64::from(*kind));
            let key = (part, order, corpse.cut.wounds);
            let known = match self.slices.get(&key) {
                Some(&known) => known,
                None => {
                    let made = match corpse.cut.slice(&rig.skeleton, &self.parts[part]) {
                        None => None,
                        Some(Hold2::Whole) => Some(part),
                        Some(Hold2::Sliced(cut)) => cut.part(&self.parts[part], bare).map(|part| {
                            self.parts.push(part);
                            // Le visage d'un mort ne joue plus rien.
                            self.faces.parts.push(None);
                            self.parts.len() - 1
                        }),
                    };
                    self.slices.insert(key, made);
                    made
                }
            };
            out.extend(known);
        }
        out
    }

    /// Les membres qui viennent d'être perdus en scène.
    pub fn take_tears(&mut self) -> Vec<Tear> {
        std::mem::take(&mut self.tears)
    }

    /// Où en sont les deux bouts d'une coupe : le moignon du corps, puis celui du membre s'il est
    /// entier, chacun avec la direction vers laquelle il regarde.
    pub fn stumps(&self, reference: u32, kind: u8) -> [Option<(V3, V3)>; 2] {
        let find = || {
            let person = self.resident(reference)?;
            let corpse = self.morgue.corpses.get(&person)?;
            let (rank, (_, lead, frozen)) = corpse.cut.lost.iter().enumerate().find(|(_, (k, ..))| *k == kind)?;
            let root = corpse.cut.roots[usize::from(kind)]?;
            let above = self.rig_of(person).skeleton.bones[root].parent?;
            let count = frozen.len();
            let who = &self.crowd.people()[person];
            let placed = super::corpse::frame_of(&self.standing(person).0, who.scale.abs().max(1e-3));
            let holder = corpse.cut.holder(&self.rig_of(person).skeleton, kind);
            let of = |block: usize| {
                let start = count + 1 + block * count;
                Some((corpse.pose.get(start + root)?.translation, corpse.pose.get(start + above)?.translation, corpse.pose.get(*lead)?))
            };
            let (at, from, _) = of(corpse.cut.block(holder))?;
            let seen = |at: V3, way: V3| (placed.apply_point(at), unit(placed.apply_normal(unit(way))));
            let body = (!corpse.cut.wounds.lost(holder)).then(|| seen(at, std::array::from_fn(|k| at[k] - from[k])));
            let limb = (!corpse.cut.wounds.lost(kind)).then(|| of(rank + 1)).flatten();
            Some([body, limb.map(|(at, from, _)| seen(at, std::array::from_fn(|k| from[k] - at[k])))])
        };
        find().unwrap_or([None, None])
    }

    /// Le mort que ce rayon touche en premier, à quelle distance, et le membre touché.
    pub fn corpse_struck(&self, origin: V3, way: V3, range: f32) -> Option<(u32, f32, Option<usize>)> {
        self.morgue
            .corpses
            .iter()
            .filter(|(_, corpse)| !corpse.unseen)
            .filter_map(|(&person, corpse)| {
                let who = &self.crowd.people()[person];
                let near: V3 = std::array::from_fn(|k| who.position[k] - origin[k]);
                let along = (0..3).map(|k| near[k] * way[k]).sum::<f32>().clamp(0.0, range);
                let off = (0..3).map(|k| (near[k] - way[k] * along).powi(2)).sum::<f32>();
                // Le sol sous le corps, et non son milieu : la marge est large.
                if off > (corpse.extent + 60.0).powi(2) {
                    return None;
                }
                corpse.doll.ray(origin, way, range).map(|(far, bone)| (who.reference, far, Some(bone)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Le membre de `parts` auquel appartient cet os, sur le corps de `reference`.
    pub fn limb_of<'a>(&self, reference: u32, bone: usize, parts: &'a [vats::Part]) -> Option<&'a vats::Part> {
        let skeleton = &self.rig_of(self.resident(reference)?).skeleton;
        let roots: Vec<(usize, &vats::Part)> = parts.iter().filter_map(|part| Some((skeleton.find(&part.root)?, part))).collect();
        std::iter::successors(Some(bone), |&b| skeleton.bones.get(b)?.parent)
            .find_map(|b| roots.iter().find(|(root, _)| *root == b).map(|(_, part)| *part))
            .or_else(|| parts.iter().find(|part| part.kind == 0))
    }
}

/// À quelle vitesse un membre quitte le corps, en plus de l'élan qu'il avait : un mètre et demi par
/// seconde. L'essentiel lui vient du coup.
const KICK: f32 = 105.0;

fn unit(v: V3) -> V3 {
    let far = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if far > 1e-5 { v.map(|x| x / far) } else { [0.0, 0.0, 1.0] }
}
