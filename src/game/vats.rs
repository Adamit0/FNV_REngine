//! Le choix des cibles : un instantané de la scène, et la file des attaques voulues. Rien n'est
//! dépensé ni tiré avant que le joueur accepte : c'est `playback` qui joue la file.

mod panel;
pub use panel::Panel;

use super::{
    character::SKILLS,
    script::{self, Machine, point},
};
use crate::formats::esm::{EsmContents, Weapon, vats::Part};
use crate::render::{camera::Mat4, ui::Rect};

/// Projection dans la portion visible de l'écran, de (0,0) en haut à gauche à (1,1).
pub fn project(m: &Mat4, p: [f32; 3]) -> Option<[f32; 2]> {
    let [x, y, z, w] = clip(m, p);
    if w.is_finite() && w > 0. && x.abs() <= w && y.abs() <= w && (0. ..=w).contains(&z) {
        Some([0.5 + 0.5 * x / w, 0.5 - 0.5 * y / w])
    } else {
        None
    }
}

/// La même projection pour ce qui dépasse du cadre, ramenée près de ses bords. Rien derrière l'œil.
pub fn place(m: &Mat4, p: [f32; 3]) -> Option<[f32; 2]> {
    let [x, y, _, w] = clip(m, p);
    (w > 0. && x.is_finite() && y.is_finite()).then(|| [0.5 + 0.5 * x / w, 0.5 - 0.5 * y / w].map(|v| v.clamp(-0.5, 1.5)))
}

fn clip(m: &Mat4, [x, y, z]: [f32; 3]) -> [f32; 4] {
    [0, 1, 2, 3].map(|i| m[i] * x + m[4 + i] * y + m[8 + i] * z + m[12 + i])
}

mod cost;
pub(crate) mod flight;
pub use cost::rounds;

/// Ce que coûte une attaque avec l'arme en main, ou rien si le V.A.T.S. ne sait pas s'en servir.
pub fn price(data: &EsmContents, machine: &mut Machine, ap: f32) -> Option<f32> {
    cost::Budget::for_weapon(data, machine, ap).map(|b| b.cost)
}

/// Le record réservé aux mains vides.
pub const FISTS: u32 = 0x1f4;

/// Avec quoi le joueur attaque : l'arme équipée, ou ses poings.
pub fn in_hand(machine: &Machine) -> u32 {
    match machine.player().weapon {
        0 => FISTS,
        weapon => weapon,
    }
}

/// Les distances d'un coup, d'un corps à l'autre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reach {
    /// Jusqu'où l'attaque peut se choisir : le joueur s'élance pour la porter.
    pub strike: f32,
    /// Où il s'arrête pour frapper.
    pub stand: f32,
}

/// L'allonge d'une arme de mêlée, ou rien pour les autres.
///
/// L'exécutable garde sa formule. On prend celle que ses réglages dessinent : `fCombatDistance` (128)
/// fois l'allonge de l'arme, doublée dans le V.A.T.S. par `fVATSMeleeReachMult`. Le joueur s'arrête à
/// `fVATS…WarpDistanceMult` d'une allonge ordinaire, soit 69 unités pour un poing et 82 pour une
/// lame. Les animations le confirment : à l'instant du coup, la main est de 46 à 64 unités devant le
/// corps, et le corps d'en face en fait 24 de rayon.
pub fn reach(data: &EsmContents, weapon: &Weapon) -> Option<Reach> {
    let warp = match weapon.anim_type {
        0 => data.setting("fVATSH2HWarpDistanceMult", 0.27),
        1 | 2 => data.setting("fVATSMeleeWarpDistanceMult", 0.32),
        _ => return None,
    };
    let span = data.setting("fCombatDistance", 128.) * data.setting("fVATSMeleeReachMult", 2.);
    let own = if weapon.reach > 0. { weapon.reach } else { 1. };
    Some(Reach { strike: span * own, stand: span * warp })
}

pub struct Aim {
    weapon: u32,
    base: f32,
    loss: f32,
    /// L'allonge d'une arme de mêlée. Au-delà, aucune chance ; en deçà, la distance ne compte pas.
    pub reach: Option<f32>,
}

/// Ce qu'ajoute à la dispersion une compétence d'arme encore basse, en degrés : 0,5 à zéro, rien à 100.
pub(crate) fn clumsiness(data: &EsmContents, weapon: u32, skills: &[u8]) -> Option<f32> {
    let code = *data.magic.weapon_skills.get(&weapon)?;
    let rank = SKILLS.iter().position(|s| script::actor_value_code(s.editor_id) == Some(code))?;
    let skill = f32::from(*skills.get(rank)?);
    let penalty = data.setting("fGunSpreadSkillBase", 0.5) + skill * data.setting("fGunSpreadSkillMult", -0.005);
    Some(penalty.max(0.))
}

impl Aim {
    /// Estimation pour l'arme en main. Le plugin fournit la chance du membre et
    /// celle de l'arme, mais pas la formule de l'exécutable. On déduit du total
    /// le rayon du cône de dispersion à cette distance, pondéré par le GMST.
    pub fn new(data: &EsmContents, machine: &mut Machine, skills: &[u8]) -> Option<Self> {
        let weapon = in_hand(machine);
        let gun = data.weapons.get(&weapon)?;
        if let Some(reach) = reach(data, gun) {
            return Some(Self { weapon, base: f32::from(gun.vats_chance), loss: 0., reach: Some(reach.strike) });
        }
        let penalty = match gun.anim_type {
            3..=9 => clumsiness(data, weapon, skills)?,
            13 => clumsiness(data, weapon, skills).unwrap_or(0.),
            _ => return None,
        };
        let spread = machine.through_perks(point::SPREAD, gun.min_spread + penalty, weapon, 0);
        let degrees = (spread * data.setting("fVATSSpreadMult", 1.1)).clamp(0., 179.);
        let loss = (0.5 * degrees).to_radians().tan() * data.setting("fVATSDistanceFactor", 2.).max(0.);
        loss.is_finite().then_some(Self { weapon, base: f32::from(gun.vats_chance), loss, reach: None })
    }

    pub fn estimate(&self, machine: &mut Machine, target: u32, part: &Part, distance: f32) -> u8 {
        if self.reach.is_some_and(|reach| distance > reach) {
            return 0;
        }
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
    /// Où est l'os, dans le monde puis à l'écran. Le second suit la caméra.
    pub world: [f32; 3],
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

    /// Le milieu du corps, que la caméra regarde.
    pub fn heart(&self) -> [f32; 3] {
        self.limbs[self.center()].world
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    NextTarget(i32),
    NextLimb(i32),
    Pick(usize),
    /// Ajouter une attaque sur le membre désigné.
    Attack,
    /// Retirer la dernière attaque, ou sortir s'il n'y en a pas.
    Back,
    /// Jouer la file.
    Accept,
    Exit,
}

/// Une attaque voulue.
#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    pub form: u32,
    /// Le nom de la cible, puis celui du membre.
    pub name: String,
    pub limb: String,
    pub kind: u8,
    pub chance: u8,
}

/// Pourquoi une attaque ne s'ajoute pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    LowPoints,
    NoAmmo,
    NoChance,
    /// Grenades et mines : le moteur ne sait pas encore les jouer ici.
    NoGun,
}

/// Ce qu'une action a changé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Moved,
    Queued,
    Removed,
    Refused(Refusal),
    Accepted,
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Buttons {
    Keyboard,
    Xbox,
    PlayStation,
}

pub struct Selection {
    buttons: Buttons,
    targets: Vec<Target>,
    target: usize,
    limb: usize,
    hot: Vec<(Rect, Action)>,
    bones: Vec<[f32; 2]>,
    hover: Option<Action>,
    budget: Option<cost::Budget>,
    queue: Vec<Order>,
}

impl Selection {
    /// Se fier à la famille que SDL indique au jeu, y compris via Steam Input.
    pub(crate) fn button_hints(&mut self, pad: Option<&str>) {
        self.buttons = match pad {
            Some("Xbox") => Buttons::Xbox,
            Some("DualShock" | "DualSense") => Buttons::PlayStation,
            _ => Buttons::Keyboard,
        };
    }

    pub fn new(mut targets: Vec<Target>) -> Option<Self> {
        targets.retain(|t| !t.limbs.is_empty());
        targets.sort_by(|a, b| a.point()[0].total_cmp(&b.point()[0]).then(a.form.cmp(&b.form)));
        let distance = |t: &Target| {
            let [x, y] = t.point();
            (x - 0.5).powi(2) + (y - 0.5).powi(2)
        };
        let target = targets.iter().enumerate().min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))?.0;
        let limb = targets[target].center();
        Some(Self { buttons: Buttons::Keyboard, targets, target, limb, hot: Vec::new(), bones: Vec::new(), hover: None, budget: None, queue: Vec::new() })
    }

    pub fn price(&mut self, data: &EsmContents, machine: &mut Machine, ap: f32) {
        self.budget = cost::Budget::for_weapon(data, machine, ap);
    }

    pub fn readout(&self) -> Option<String> {
        self.budget.as_ref().map(cost::Budget::label)
    }

    pub fn queue(&self) -> &[Order] {
        &self.queue
    }

    pub fn take_queue(&mut self) -> Vec<Order> {
        std::mem::take(&mut self.queue)
    }

    /// Les PA que la file prendra.
    pub fn reserved(&self) -> f32 {
        self.budget.as_ref().map_or(0., |b| b.cost * self.queue.len() as f32)
    }

    /// La caméra a bougé : les os aussi, à l'écran. Un membre peut sortir du cadre ; son libellé
    /// reste au bord.
    pub fn reproject(&mut self, m: &Mat4) {
        for limb in self.targets.iter_mut().flat_map(|t| &mut t.limbs) {
            if let Some(point) = place(m, limb.world) {
                limb.point = point;
            }
        }
    }

    pub fn current(&self) -> (&Target, &Limb) {
        let target = &self.targets[self.target];
        (target, &target.limbs[self.limb])
    }

    pub fn count(&self) -> usize {
        self.targets.len()
    }

    #[cfg(test)]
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

    pub fn apply(&mut self, action: Action) -> Outcome {
        let next = |i: usize, delta: i32, len: usize| (i as i64 + i64::from(delta)).rem_euclid(len as i64) as usize;
        self.hover = None;
        match action {
            Action::NextTarget(n) => {
                if self.targets.len() == 1 {
                    return Outcome::Moved;
                }
                self.bones.clear();
                self.target = next(self.target, n, self.targets.len());
                self.limb = self.targets[self.target].center();
                self.hot.clear();
            }
            Action::NextLimb(n) => self.limb = next(self.limb, n, self.targets[self.target].limbs.len()),
            Action::Pick(i) if i < self.targets[self.target].limbs.len() => self.limb = i,
            Action::Pick(_) => {}
            Action::Attack => {
                return match self.attack() {
                    Ok(order) => {
                        self.queue.push(order);
                        Outcome::Queued
                    }
                    Err(why) => Outcome::Refused(why),
                };
            }
            Action::Back => return if self.queue.pop().is_some() { Outcome::Removed } else { Outcome::Closed },
            Action::Accept if self.queue.is_empty() => {}
            Action::Accept => return Outcome::Accepted,
            Action::Exit => return Outcome::Closed,
        }
        Outcome::Moved
    }

    fn attack(&self) -> Result<Order, Refusal> {
        let budget = self.budget.as_ref().ok_or(Refusal::NoGun)?;
        let (target, limb) = self.current();
        let chance = limb.chance.ok_or(Refusal::NoGun)?;
        if chance == 0 {
            return Err(Refusal::NoChance);
        }
        budget.allows(self.queue.len())?;
        Ok(Order { form: target.form, name: target.name.clone(), limb: limb.name.clone(), kind: limb.kind, chance })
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
            limbs: (0..n).map(|i| Limb { kind: 1 - i, name: String::new(), world: [0.; 3], point: [x, 0.5], chance: Some(70), condition: 1. }).collect(),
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
        assert_eq!(s.apply(Action::Exit), Outcome::Closed);
    }

    #[test]
    fn the_queue_reserves_points_and_back_empties_it_before_leaving() {
        let mut data = EsmContents::default();
        data.weapons.insert(1, crate::formats::esm::Weapon { anim_type: 6, vats_cost: Some(30.), ..Default::default() });
        let mut m = Machine::load(&data);
        m.equip_weapon(1);
        let limb = |kind, chance| Limb { name: format!("{kind}"), kind, world: [0.; 3], point: [0.5; 2], chance, condition: 1. };
        let mut s = Selection::new(vec![Target { form: 7, name: "A".into(), health: 1., limbs: vec![limb(0, Some(80)), limb(1, Some(0))] }]).unwrap();
        assert_eq!(s.apply(Action::Attack), Outcome::Refused(Refusal::NoGun));
        s.price(&data, &mut m, 65.);
        assert_eq!(s.apply(Action::Accept), Outcome::Moved, "rien à jouer");
        assert_eq!([(); 3].map(|_| s.apply(Action::Attack)), [Outcome::Queued, Outcome::Queued, Outcome::Refused(Refusal::LowPoints)]);
        assert_eq!((s.queue().len(), s.reserved()), (2, 60.));
        s.apply(Action::Pick(1));
        assert_eq!(s.apply(Action::Attack), Outcome::Refused(Refusal::NoChance));
        assert_eq!((s.apply(Action::Back), s.reserved()), (Outcome::Removed, 30.));
        assert_eq!(s.apply(Action::Accept), Outcome::Accepted);
        assert_eq!(s.take_queue(), [Order { form: 7, name: "A".into(), limb: "0".into(), kind: 0, chance: 80 }]);
        assert_eq!(s.apply(Action::Back), Outcome::Closed);
    }

    #[test]
    fn limbs_follow_the_camera_even_outside_the_frame() {
        let mut s = Selection::new(vec![Target {
            form: 1, name: String::new(), health: 1.,
            limbs: vec![Limb { name: String::new(), kind: 0, world: [20., 0., -5.], point: [0.5; 2], chance: None, condition: 1. }],
        }]).unwrap();
        s.reproject(&perspective_rh(1., 1., 1., 100.));
        assert_eq!(s.current().1.point, [1.5, 0.5]);
    }

    #[test]
    fn absolute_chance_and_ceiling() {
        let mut m = Machine::load(&EsmContents::default());
        let mut aim = Aim { weapon: 7, base: 20., loss: 0.01, reach: None };
        let mut part = Part { name: String::new(), bone: String::new(), root: String::new(), kind: 1, value: 25, health: 20, chance: 80, absolute: false, ..Default::default() };
        assert_eq!(aim.estimate(&mut m, 1, &part, 10.), 95);
        assert_eq!(aim.estimate(&mut m, 1, &part, 2000.), 80);
        assert_eq!(aim.estimate(&mut m, 1, &part, 11000.), 0);
        part.chance = 0;
        assert_eq!(aim.estimate(&mut m, 1, &part, 1.), 0);
        part.chance = 80;
        part.absolute = true;
        assert_eq!(aim.estimate(&mut m, 1, &part, 1.), 80);
        assert_eq!(aim.estimate(&mut m, 1, &part, 9999.), 80);
        // Une lame ne perd rien avec la distance, mais ne va pas plus loin que son allonge.
        (aim.loss, aim.reach, part.absolute) = (0., Some(256.), false);
        part.chance = 50;
        assert_eq!([10., 256., 257.].map(|far| aim.estimate(&mut m, 1, &part, far)), [70, 70, 0]);
    }

    #[test]
    fn a_blow_reaches_further_than_where_it_lands() {
        let data = EsmContents::default();
        let of = |anim_type, reach_| reach(&data, &Weapon { anim_type, reach: reach_, ..Default::default() });
        assert_eq!(of(0, 0.).unwrap().strike, 256., "les poings n'ont pas d'allonge écrite");
        assert!((of(0, 0.).unwrap().stand - 69.12).abs() < 0.01);
        assert_eq!(of(1, 0.5).unwrap().strike, 128.);
        assert!((of(2, 1.2).unwrap().stand - 81.92).abs() < 0.01);
        assert_eq!(of(3, 1.), None);
    }
}
