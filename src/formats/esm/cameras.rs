//! Les caméras du V.A.T.S. : les plans (`CAMS`) et les enchaînements qui les emploient (`CPTH`).
//!
//! `FalloutNV.esm` décrit 276 plans et 417 enchaînements. Un plan nomme un modèle de
//! `meshes\vatscameras\`, qui n'est qu'un nœud animé, dit autour de qui le poser et vers qui le
//! tourner, et porte **son propre ralenti** : `DocuCamGunRight01c` fait vivre la cible à un
//! dixième de sa vitesse et le tireur à un tiers. Les enchaînements forment un arbre de
//! conditions, comme les gestes : le jeu prend la première branche dont les siennes tiennent.

use std::collections::HashMap;

use super::dialogue::{Condition, Operand, parse_conditions};
use super::gestures::in_order;
use super::{f32_at, string_subrecord, subrecord, subrecords, u32_at};

/// Ce que le plan attend pour commencer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Moment {
    /// Le tireur vise et fait feu.
    #[default]
    Shoot,
    /// Le projectile vole. Il faut le montrer : voir [`Cameras::choose`].
    Fly,
    /// Il arrive.
    Hit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Who {
    #[default]
    Attacker,
    Projectile,
    Target,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shot {
    /// Le modèle de la caméra, sous `meshes\`.
    pub model: String,
    pub moment: Moment,
    pub place: Who,
    pub aim: Who,
    /// Suivre l'os touché plutôt que le corps : l'inverse du bit 2 des drapeaux.
    pub limb: bool,
    /// Reprendre l'animation du modèle à zéro, même si le plan précédent était du même.
    pub restart: bool,
    /// Vitesse du temps, puis ce que le tireur et la cible en font.
    pub world: f32,
    pub player: f32,
    pub target: f32,
    /// Durées réelles, en secondes : le plan tient au moins l'une, au plus l'autre.
    pub longest: f32,
    pub shortest: f32,
    /// Où regarder entre les deux acteurs, de 0 (celui que vise le plan) à 1 (l'autre).
    pub between: f32,
    /// L'effet d'image du plan (`IMAD`), ou 0.
    pub effect: u32,
}

#[derive(Debug, Clone, Default)]
struct Path {
    conditions: Vec<Condition>,
    shots: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Cameras {
    shots: HashMap<u32, Shot>,
    paths: HashMap<u32, Path>,
    /// La branche où est rangé chaque enchaînement, et celui d'avant.
    family: HashMap<u32, (u32, u32)>,
    branches: HashMap<u32, Vec<u32>>,
}

impl Cameras {
    pub(super) fn read_shot(&mut self, form: u32, body: &[u8]) {
        let Some(data) = subrecord(body, b"DATA").filter(|d| d.len() >= 40) else { return };
        let Some(model) = string_subrecord(body, b"MODL") else { return };
        let who = |code| match code {
            0 => Who::Attacker,
            1 => Who::Projectile,
            _ => Who::Target,
        };
        let moment = match u32_at(data, 0) {
            0 | 3 => Moment::Shoot,
            1 => Moment::Fly,
            _ => Moment::Hit,
        };
        let flags = u32_at(data, 12);
        let number = |at| Some(f32_at(data, at)).filter(|v: &f32| v.is_finite()).unwrap_or(0.);
        let speed = |at| number(at).clamp(0.01, 10.);
        self.shots.insert(form, Shot {
            model: format!(r"meshes\{model}"),
            moment,
            place: who(u32_at(data, 4)),
            aim: who(u32_at(data, 8)),
            limb: flags & 4 == 0,
            restart: flags & 32 != 0,
            player: speed(16),
            target: speed(20),
            world: speed(24),
            longest: number(28),
            shortest: number(32),
            between: (data.len() >= 40).then(|| number(36)).unwrap_or(0.).clamp(0., 100.) / 100.,
            effect: subrecord(body, b"MNAM").filter(|d| d.len() >= 4).map_or(0, |d| u32_at(d, 0)),
        });
    }

    pub(super) fn read_path(&mut self, form: u32, body: &[u8]) {
        let family = subrecord(body, b"ANAM").filter(|d| d.len() >= 8);
        self.family.insert(form, family.map_or((0, 0), |d| (u32_at(d, 0), u32_at(d, 4))));
        let shots = subrecords(body).filter(|&(sig, d)| sig == b"SNAM" && d.len() >= 4).map(|(_, d)| u32_at(d, 0));
        self.paths.insert(form, Path { conditions: parse_conditions(body), shots: shots.collect() });
    }

    pub(super) fn settle(&mut self) {
        self.branches = in_order(self.family.iter().map(|(&form, &(parent, previous))| (form, parent, previous)));
    }

    /// Les plans du premier enchaînement qui convient. `value` rend ce que vaut la fonction d'une
    /// condition, ou rien si le moteur ne la connaît pas ; `usable` dit si l'on peut filmer ces
    /// plans d'ici.
    ///
    /// Beaucoup de feuilles sont vides dans New Vegas (`DefaultHitRight01` et ses voisines, que le
    /// jeu a remplacées) : on passe à la suivante. Les plans qui suivent le projectile sont
    /// écartés, faute de projectile à montrer.
    pub fn choose(
        &self,
        value: &mut dyn FnMut(&Condition) -> Option<f32>,
        usable: &mut dyn FnMut(&[&Shot]) -> bool,
    ) -> Option<Vec<Shot>> {
        self.descend(0, 0, value, usable)
    }

    fn descend(
        &self,
        parent: u32,
        depth: u32,
        value: &mut dyn FnMut(&Condition) -> Option<f32>,
        usable: &mut dyn FnMut(&[&Shot]) -> bool,
    ) -> Option<Vec<Shot>> {
        if depth > 16 {
            return None;
        }
        for form in self.branches.get(&parent)? {
            let Some(path) = self.paths.get(form) else { continue };
            if !holds(&path.conditions, value) {
                continue;
            }
            if let Some(shots) = self.descend(*form, depth + 1, value, usable) {
                return Some(shots);
            }
            let shots: Vec<&Shot> = path.shots.iter().filter_map(|s| self.shots.get(s)).collect();
            let shown = |s: &&Shot| {
                s.moment != Moment::Fly && s.place != Who::Projectile && s.aim != Who::Projectile
            };
            if !shots.is_empty() && shots.iter().all(shown) && usable(&shots) {
                return Some(shots.into_iter().cloned().collect());
            }
        }
        None
    }
}

/// Toutes les conditions tiennent ; celles que joint un « OU » comptent pour une.
fn holds(conditions: &[Condition], value: &mut dyn FnMut(&Condition) -> Option<f32>) -> bool {
    let mut group = false;
    for (i, condition) in conditions.iter().enumerate() {
        group |= match condition.operand {
            Operand::Number(n) => value(condition).is_some_and(|v| condition.compare.holds(v, n)),
            Operand::Global(_) => false,
        };
        if condition.or && i + 1 < conditions.len() {
            continue;
        }
        if !group {
            return false;
        }
        group = false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::dialogue::{Compare, RunOn};

    fn field(body: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        body.extend(kind);
        body.extend((data.len() as u16).to_le_bytes());
        body.extend(data);
    }

    fn shot(moment: u32, place: u32) -> Vec<u8> {
        let mut b = Vec::new();
        field(&mut b, b"MODL", b"VATSCameras\\A.nif\0");
        let mut data: Vec<u8> = [moment, place, 2, 7u32].iter().flat_map(|v| v.to_le_bytes()).collect();
        data.extend([3.2f32, 0.1, 0.1, 5.8, 2., 50.].iter().flat_map(|v| v.to_le_bytes()));
        field(&mut b, b"DATA", &data);
        field(&mut b, b"MNAM", &9u32.to_le_bytes());
        b
    }

    fn path(parent: u32, previous: u32, shots: &[u32]) -> Vec<u8> {
        let mut b = Vec::new();
        field(&mut b, b"ANAM", &[parent.to_le_bytes(), previous.to_le_bytes()].concat());
        for s in shots {
            field(&mut b, b"SNAM", &s.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_shot_carries_its_own_slow_motion() {
        let mut c = Cameras::default();
        c.read_shot(1, &shot(2, 0));
        let s = &c.shots[&1];
        assert_eq!((s.moment, s.place, s.aim, s.limb, s.restart), (Moment::Hit, Who::Attacker, Who::Target, false, false));
        assert_eq!((s.player, s.target, s.world), (3.2, 0.1, 0.1));
        assert_eq!((s.longest, s.shortest, s.between, s.effect), (5.8, 2., 0.5, 9));
        c.read_shot(2, &shot(2, 0)[..40]);
        assert!(!c.shots.contains_key(&2), "un plan tronqué ne filme rien");
    }

    #[test]
    fn empty_leaves_and_projectile_shots_give_way_to_the_next_branch() {
        let mut c = Cameras::default();
        c.read_shot(1, &shot(0, 0));
        c.read_shot(2, &shot(1, 1));
        c.read_path(20, &path(10, 0, &[]));
        c.read_path(21, &path(10, 20, &[2]));
        c.read_path(10, &path(0, 0, &[]));
        c.read_path(11, &path(0, 10, &[1]));
        c.settle();
        let got = c.choose(&mut |_| None, &mut |_| true).unwrap();
        assert_eq!(got, [c.shots[&1].clone()]);
        assert!(c.choose(&mut |_| None, &mut |_| false).is_none());
    }

    #[test]
    fn or_joins_a_condition_to_the_next_and_unknown_ones_fail() {
        let when = |function, or| Condition {
            compare: Compare::Equal, or, operand: Operand::Number(1.), function, params: [0; 2], run_on: RunOn::Subject,
        };
        let mut value = |c: &Condition| match c.function {
            1 => Some(1.),
            2 => Some(0.),
            _ => None,
        };
        assert!(holds(&[], &mut value));
        assert!(holds(&[when(2, true), when(1, false)], &mut value));
        assert!(holds(&[when(1, true), when(3, false), when(1, false)], &mut value));
        assert!(!holds(&[when(1, false), when(2, false)], &mut value));
        assert!(!holds(&[when(3, false)], &mut value));
    }
}
