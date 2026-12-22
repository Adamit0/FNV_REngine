//! Une visée est un instantané de la scène, sans dépense de PA ni tir.
//! Les coordonnées projetées servent aussi à classer les cibles de gauche à droite.

mod panel;
pub use panel::Panel;

use super::{
    character::SKILLS,
    script::{self, Machine, point},
};
use crate::formats::esm::{EsmContents, vats::Part};
use crate::render::{camera::Mat4, ui::Rect};

/// Projection dans la portion visible de l'écran, de (0,0) en haut à gauche à (1,1).
pub fn project(m: &Mat4, [x, y, z]: [f32; 3]) -> Option<[f32; 2]> {
    let [x, y, z, w] = [0, 1, 2, 3].map(|i| m[i] * x + m[4 + i] * y + m[8 + i] * z + m[12 + i]);
    if w.is_finite() && w > 0. && x.abs() <= w && y.abs() <= w && (0. ..=w).contains(&z) {
        Some([0.5 + 0.5 * x / w, 0.5 - 0.5 * y / w])
    } else {
        None
    }
}

mod cost;

pub struct Aim {
    weapon: u32,
    base: f32,
    loss: f32,
}

impl Aim {
    /// Estimation pour une arme de tir. Le plugin fournit la chance du membre et
    /// celle de l'arme, mais pas la formule de l'exécutable. On déduit du total
    /// le rayon du cône de dispersion à cette distance, pondéré par le GMST.
    /// Le menu marque cette estimation d'un « ~ ».
    pub fn new(data: &EsmContents, machine: &mut Machine, skills: &[u8]) -> Option<Self> {
        let weapon = machine.player().weapon;
        let gun = data.weapons.get(&weapon)?;
        if !(3..=9).contains(&gun.anim_type) {
            return None;
        }
        let code = *data.magic.weapon_skills.get(&weapon)?;
        let rank = SKILLS.iter().position(|s| script::actor_value_code(s.editor_id) == Some(code))?;
        let skill = f32::from(*skills.get(rank)?);
        let penalty = data.setting("fGunSpreadSkillBase", 0.5) + skill * data.setting("fGunSpreadSkillMult", -0.005);
        let spread = machine.through_perks(point::SPREAD, gun.min_spread + penalty.max(0.), weapon, 0);
        let degrees = (spread * data.setting("fVATSSpreadMult", 1.1)).clamp(0., 179.);
        let loss = (0.5 * degrees).to_radians().tan() * data.setting("fVATSDistanceFactor", 2.).max(0.);
        loss.is_finite().then_some(Self { weapon, base: f32::from(gun.vats_chance), loss })
    }

    pub fn estimate(&self, machine: &mut Machine, target: u32, part: &Part, distance: f32) -> u8 {
        let chance = f32::from(part.chance);
        // Les hologrammes invulnérables déclarent zéro. Une arme précise
        // ne les rend pas vulnérables.
        if part.chance == 0 || part.absolute {
            return part.chance.min(100);
        }
        let base = (chance + self.base - distance * self.loss).max(0.);
        machine.vats_chance(base, self.weapon, target, part.value).round().clamp(0., 95.) as u8
    }
}

#[derive(Debug)]
pub struct Limb {
    pub name: String,
    pub kind: u8,
    pub point: [f32; 2],
    pub chance: Option<u8>,
    /// Intégrité du membre, de 0 à 1. Indépendante des chances d'atteindre l'os.
    pub condition: f32,
}

#[derive(Debug)]
pub struct Target {
    pub form: u32,
    pub name: String,
    pub health: f32,
    pub limbs: Vec<Limb>,
}

impl Target {
    fn center(&self) -> usize {
        self.limbs.iter().position(|l| l.kind == 0).unwrap_or(0)
    }

    fn point(&self) -> [f32; 2] {
        self.limbs[self.center()].point
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    NextTarget(i32),
    NextLimb(i32),
    Pick(usize),
    Exit,
}

pub struct Selection {
    targets: Vec<Target>,
    target: usize,
    limb: usize,
    hot: Vec<(Rect, Action)>,
    bones: Vec<[f32; 2]>,
    hover: Option<Action>,
    budget: Option<cost::Budget>,
}

impl Selection {
    pub fn new(mut targets: Vec<Target>) -> Option<Self> {
        targets.retain(|t| !t.limbs.is_empty());
        targets.sort_by(|a, b| a.point()[0].total_cmp(&b.point()[0]).then(a.form.cmp(&b.form)));
        let distance = |t: &Target| {
            let [x, y] = t.point();
            (x - 0.5).powi(2) + (y - 0.5).powi(2)
        };
        let target = targets.iter().enumerate().min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))?.0;
        let limb = targets[target].center();
        Some(Self { targets, target, limb, hot: Vec::new(), bones: Vec::new(), hover: None, budget: None })
    }

    pub fn price(&mut self, data: &EsmContents, machine: &mut Machine, ap: f32) {
        self.budget = cost::Budget::for_weapon(data, machine, ap);
    }

    pub fn readout(&self) -> Option<String> {
        self.budget.as_ref().map(cost::Budget::label)
    }

    pub fn current(&self) -> (&Target, &Limb) {
        let target = &self.targets[self.target];
        (target, &target.limbs[self.limb])
    }

    pub fn count(&self) -> usize {
        self.targets.len()
    }

    pub fn restore(&mut self, form: u32, kind: u8) {
        if let Some(i) = self.targets.iter().position(|t| t.form == form) {
            let target = &self.targets[i];
            self.target = i;
            self.limb = target.limbs.iter().position(|l| l.kind == kind).unwrap_or_else(|| target.center());
        }
    }

    pub fn at(&self, cursor: [f32; 2]) -> Option<Action> {
        if let Some(&(_, action)) = self.hot.iter().find(|(rect, _)| rect.contains(cursor)) {
            return Some(action);
        }
        // On peut viser l'os lui-même, même si le libellé a dû être décalé.
        let distance = |p: &[f32; 2]| (p[0] - cursor[0]).powi(2) + (p[1] - cursor[1]).powi(2);
        self.bones
            .iter()
            .enumerate()
            .filter(|(_, p)| distance(p) <= 28. * 28.)
            .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
            .map(|(i, _)| Action::Pick(i))
    }

    pub fn hover(&mut self, cursor: [f32; 2]) {
        self.hover = self.at(cursor);
        if let Some(Action::Pick(i)) = self.hover {
            self.limb = i;
        }
    }

    /// Renvoie vrai quand il faut quitter l'écran.
    pub fn apply(&mut self, action: Action) -> bool {
        let next = |i: usize, delta: i32, len: usize| (i as i64 + i64::from(delta)).rem_euclid(len as i64) as usize;
        self.hover = None;
        match action {
            Action::NextTarget(n) => {
                if self.targets.len() == 1 {
                    return false;
                }
                self.bones.clear();
                self.target = next(self.target, n, self.targets.len());
                self.limb = self.targets[self.target].center();
                self.hot.clear();
            }
            Action::NextLimb(n) => self.limb = next(self.limb, n, self.targets[self.target].limbs.len()),
            Action::Pick(i) if i < self.targets[self.target].limbs.len() => self.limb = i,
            Action::Pick(_) => {}
            Action::Exit => return true,
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::camera::perspective_rh;

    #[test]
    fn only_in_front_and_inside_the_frame() {
        let m = perspective_rh(1., 1., 1., 100.);
        assert_eq!(project(&m, [0., 0., -5.]), Some([0.5, 0.5]));
        let [x, y] = project(&m, [1., 1., -5.]).unwrap();
        assert!(x > 0.5 && y < 0.5);
        for p in [[0., 0., -0.5], [0., 0., 2.], [0., 0., -101.], [9., 0., -5.], [0., f32::NAN, -4.]] {
            assert_eq!(project(&m, p), None);
        }
    }

    #[test]
    fn selection_wraps_and_forgets_the_previous_targets_limbs() {
        let target = |form, x, n| Target {
            form,
            name: String::new(),
            health: 1.,
            limbs: (0..n).map(|i| Limb { kind: 1 - i, name: String::new(), point: [x, 0.5], chance: Some(70), condition: 1. }).collect(),
        };
        assert!(Selection::new(vec![target(4, 0.5, 0)]).is_none());
        let mut s = Selection::new(vec![target(3, 0.9, 1), target(1, 0.1, 1), target(2, 0.5, 2)]).unwrap();
        assert_eq!((s.current().0.form, s.current().1.kind), (2, 0));
        s.apply(Action::NextLimb(1));
        assert_eq!(s.current().1.kind, 1);
        s.apply(Action::NextTarget(-1));
        assert_eq!(s.current().0.form, 1);
        s.apply(Action::NextTarget(-1));
        s.apply(Action::Pick(1));
        assert_eq!(s.current().0.form, 3);
        s.apply(Action::NextTarget(1));
        assert_eq!(s.current().0.form, 1);
        assert!(s.apply(Action::Exit));
    }

    #[test]
    fn absolute_chance_and_ceiling() {
        let mut m = Machine::load(&EsmContents::default());
        let aim = Aim { weapon: 7, base: 20., loss: 0.01 };
        let mut part = Part { name: String::new(), bone: String::new(), root: String::new(), kind: 1, value: 25, health: 20, chance: 80, absolute: false };
        assert_eq!(aim.estimate(&mut m, 1, &part, 10.), 95);
        assert_eq!(aim.estimate(&mut m, 1, &part, 2000.), 80);
        assert_eq!(aim.estimate(&mut m, 1, &part, 11000.), 0);
        part.chance = 0;
        assert_eq!(aim.estimate(&mut m, 1, &part, 1.), 0);
        part.chance = 80;
        part.absolute = true;
        assert_eq!(aim.estimate(&mut m, 1, &part, 1.), 80);
        assert_eq!(aim.estimate(&mut m, 1, &part, 9999.), 80);
    }
}
