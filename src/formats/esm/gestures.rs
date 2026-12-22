//! Les gestes : les animations que le plugin nomme (`IDLE`), l'objet que chacune met dans la main
//! (`ANIO`), et celles qu'un paquet d'IA fait jouer.
//!
//! Le jeu décrit 1 597 gestes. Les uns sont commandés un par un — `PlayIdle VCG01DocGiveMirror`, ou
//! la colonne « geste » d'une réplique (333 répliques, 115 gestes) —, les autres sont rangés dans un
//! arbre de conditions où le moteur cherche ce que fait quelqu'un qui parle, qui écoute ou qui est
//! assis : voir [`Gestures::choose`].

pub mod flinch;

use std::collections::HashMap;

use super::dialogue::{Compare, Condition, Operand};
use super::{string_subrecord, subrecord, subrecords, u32_at};

/// Une animation nommée du plugin.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Idle {
    /// Le fichier `.kf`, sous `meshes\`. Vide pour une branche de l'arbre.
    pub path: String,
    /// Combien de fois rejouer la boucle, au moins et au plus. 255 : jusqu'à nouvel ordre.
    pub loops: (u8, u8),
    /// La branche où il est rangé, et le geste d'avant dans cette branche.
    parent: u32,
    previous: u32,
    conditions: Vec<Condition>,
}

impl Idle {
    /// La boucle ne s'arrête pas d'elle-même.
    pub fn endless(&self) -> bool {
        self.loops.1 == 255
    }
}

/// Ce qu'un paquet d'IA fait jouer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Routine {
    /// En commençant, en finissant, et quand on le redemande alors qu'il court déjà.
    pub begin: u32,
    pub end: u32,
    pub change: u32,
    /// Puis ceux-ci, dans l'ordre ou au hasard.
    pub idles: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Gestures {
    pub idles: HashMap<u32, Idle>,
    /// L'objet que montre un geste, par FormID d'`IDLE` : le Reflectron que tend Doc.
    pub props: HashMap<u32, String>,
    pub routines: HashMap<u32, Routine>,
    /// Les gestes de chaque branche, dans l'ordre où le jeu les essaie.
    branches: HashMap<u32, Vec<u32>>,
    /// Les poses d'inconscience : celles que leur propre condition réserve à qui a perdu conscience.
    limp: Vec<u32>,
}

/// Range les branches d'un arbre dont chaque élément `(lui-même, sa branche, le précédent)` nomme
/// celui qu'il suit. Les gestes et les caméras du V.A.T.S. sont rangés ainsi.
pub(super) fn in_order(family: impl Iterator<Item = (u32, u32, u32)>) -> HashMap<u32, Vec<u32>> {
    let mut after: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    for (form, parent, previous) in family {
        after.entry((parent, previous)).or_default().push(form);
    }
    for list in after.values_mut() {
        list.sort_unstable();
    }
    let parents: std::collections::HashSet<u32> = after.keys().map(|k| k.0).collect();
    let mut branches = HashMap::new();
    for parent in parents {
        let mut order = Vec::new();
        let mut waiting = after.remove(&(parent, 0)).unwrap_or_default();
        waiting.reverse();
        while let Some(form) = waiting.pop() {
            order.push(form);
            if let Some(next) = after.remove(&(parent, form)) {
                waiting.extend(next.into_iter().rev());
            }
        }
        branches.insert(parent, order);
    }
    branches
}

impl Gestures {
    pub(super) fn read_idle(&mut self, form: u32, body: &[u8]) {
        let data = subrecord(body, b"DATA").unwrap_or(&[]);
        let family = subrecord(body, b"ANAM").filter(|d| d.len() >= 8);
        let path = string_subrecord(body, b"MODL").filter(|p| p.to_ascii_lowercase().ends_with(".kf"));
        self.idles.insert(form, Idle {
            path: path.map(|p| format!(r"meshes\{p}")).unwrap_or_default(),
            loops: (data.get(1).copied().unwrap_or(0), data.get(2).copied().unwrap_or(0)),
            parent: family.map_or(0, |d| u32_at(d, 0)),
            previous: family.map_or(0, |d| u32_at(d, 4)),
            conditions: super::dialogue::parse_conditions(body),
        });
    }

    pub(super) fn read_prop(&mut self, body: &[u8]) {
        if let (Some(model), Some(idle)) =
            (string_subrecord(body, b"MODL"), subrecord(body, b"DATA").filter(|d| d.len() >= 4))
        {
            self.props.insert(u32_at(idle, 0), format!(r"meshes\{model}"));
        }
    }

    pub(super) fn read_routine(&mut self, package: u32, body: &[u8]) {
        let mut routine = Routine::default();
        // Les trois moments ont chacun leur marqueur, suivi de son geste sous la même signature.
        let mut moment: &[u8] = b"";
        for (sig, data) in subrecords(body) {
            match sig {
                b"POBA" | b"POEA" | b"POCA" => moment = sig,
                b"INAM" if data.len() >= 4 => match moment {
                    b"POBA" => routine.begin = u32_at(data, 0),
                    b"POEA" => routine.end = u32_at(data, 0),
                    b"POCA" => routine.change = u32_at(data, 0),
                    _ => {}
                },
                b"IDLA" => routine.idles = data.chunks_exact(4).map(|d| u32_at(d, 0)).collect(),
                _ => {}
            }
        }
        if routine != Routine::default() {
            self.routines.insert(package, routine);
        }
    }

    /// Range les branches une fois tout lu : chaque geste nomme celui qui le précède.
    pub(super) fn settle(&mut self) {
        /// `GetUnconscious`.
        const UNCONSCIOUS: u16 = 242;
        let reserved = |c: &Condition| {
            c.function == UNCONSCIOUS && matches!((c.compare, &c.operand), (Compare::Equal, Operand::Number(n)) if *n == 1.0)
        };
        self.limp = self
            .idles
            .iter()
            .filter(|(_, idle)| !idle.path.is_empty() && idle.conditions.iter().any(reserved))
            .map(|(&form, _)| form)
            .collect();
        self.limp.sort_unstable();

        self.branches = in_order(self.idles.iter().map(|(&form, idle)| (form, idle.parent, idle.previous)));
    }

    /// Le geste que prend en perdant conscience quelqu'un dont les séquences sont dans `folder`.
    ///
    /// Seuls quelques robots, les tourelles et les porteurs de spores en ont un : le Protectron laisse
    /// tomber les bras, le robot sentinelle s'affaisse. Les humains n'ont qu'une branche vide
    /// (`NPCUnconscious`), et restent dans la pose où ils étaient.
    pub fn limp(&self, folder: &str, holds: &mut dyn FnMut(&[Condition]) -> bool) -> Option<&str> {
        let folder = folder.to_ascii_lowercase();
        self.limp.iter().map(|form| &self.idles[form]).find_map(|idle| {
            let path = idle.path.to_ascii_lowercase();
            let own = path.strip_prefix(folder.as_str()).is_some_and(|rest| rest.starts_with('\\'));
            (own && holds(&idle.conditions)).then_some(idle.path.as_str())
        })
    }

    /// Descend l'arbre depuis `branch` : le premier geste dont les conditions tiennent, et dont une
    /// des branches donne quelque chose à jouer. `holds` répond aux conditions.
    pub fn choose(&self, branch: u32, holds: &mut dyn FnMut(&[Condition]) -> bool) -> Option<u32> {
        let idle = self.idles.get(&branch)?;
        if !idle.conditions.is_empty() && !holds(&idle.conditions) {
            return None;
        }
        let children = self.branches.get(&branch).map_or(&[][..], Vec::as_slice);
        children
            .iter()
            .find_map(|&child| self.choose(child, holds))
            .or_else(|| (!idle.path.is_empty()).then_some(branch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(parts: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (sig, data) in parts {
            out.extend_from_slice(*sig);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    fn idle(path: &str, parent: u32, previous: u32) -> Vec<u8> {
        let family = [parent.to_le_bytes(), previous.to_le_bytes()].concat();
        body(&[(b"MODL", format!("{path}\0").into_bytes()), (b"ANAM", family), (b"DATA", vec![7, 255, 255])])
    }

    #[test]
    fn a_branch_is_tried_in_its_own_order_not_in_file_order() {
        let mut gestures = Gestures::default();
        gestures.read_idle(1, &idle("IdleAnims", 0, 0));
        gestures.read_idle(2, &idle("dernier.kf", 1, 4));
        gestures.read_idle(3, &idle("premier.kf", 1, 0));
        gestures.read_idle(4, &idle("IdleAnims", 1, 3));
        gestures.settle();
        assert_eq!(gestures.branches[&1], [3, 4, 2]);
        assert_eq!(gestures.choose(1, &mut |_| true), Some(3));
        // Une branche sans rien à jouer passe la main à la suivante.
        assert_eq!(gestures.choose(4, &mut |_| true), None);
        assert!(gestures.idles[&3].endless());
        assert_eq!(gestures.idles[&3].path, r"meshes\premier.kf");
    }

    #[test]
    fn a_package_names_its_idles_after_the_moment_they_belong_to() {
        let mut gestures = Gestures::default();
        let form = |n: u32| n.to_le_bytes().to_vec();
        gestures.read_routine(9, &body(&[
            (b"IDLA", [form(1), form(2)].concat()),
            (b"POBA", vec![]), (b"INAM", form(3)),
            (b"POEA", vec![]), (b"INAM", form(0)),
            (b"POCA", vec![]), (b"INAM", form(4)),
        ]));
        assert_eq!(gestures.routines[&9], Routine { begin: 3, end: 0, change: 4, idles: vec![1, 2] });
        gestures.read_routine(10, &body(&[]));
        assert!(!gestures.routines.contains_key(&10));
    }
}
