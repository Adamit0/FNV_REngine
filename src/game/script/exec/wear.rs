//! L'usure de ce que porte le joueur.
//!
//! Le sac compte des objets, pas des exemplaires : `wear` n'ajoute que l'état des exemplaires abîmés. Le
//! premier est celui dont on se sert, les suivants sont de rechange, et tout ce qui manque à la liste est neuf.

use super::*;
use crate::formats::esm::durability::Durability;

/// En dessous des trois quarts, une arme commence à faire moins mal.
const SOUND_WEAPON: f32 = 0.75;
/// Une tenue garde tout son seuil jusqu'à la moitié. Ce qu'elle perd ensuite est une approximation : la règle
/// est dans l'exécutable du jeu, et le plugin n'en dit rien.
const SOUND_ARMOR: f32 = 0.5;

pub(super) struct Gear {
    pub(super) made: Arc<Durability>,
    lists: HashMap<u32, Vec<u32>>,
    /// Ce qu'une balle, ou un coup, ôte à l'arme (`fDamageToWeaponValue`).
    per_shot: f32,
    /// La part de ce que la tenue arrête qu'elle paie de sa solidité (`fDamageToArmorPercentage`).
    absorbed: f32,
    /// Ce que vaut une arme à bout : à feu, puis de mêlée.
    worst: [f32; 2],
    broken: String,
    /// Le joueur a déposé ces exemplaires abîmés : ils l'attendent dans l'état où il les a laissés.
    pub(super) stowed: HashMap<u32, HashMap<u32, Vec<f32>>>,
}

impl Gear {
    pub(super) fn new(esm: &EsmContents) -> Self {
        let lists = esm.durability.mends.values().filter_map(|list| Some((*list, esm.form_lists.get(list)?.clone())));
        Self {
            made: Arc::new(esm.durability.clone()),
            lists: lists.collect(),
            per_shot: esm.setting("fDamageToWeaponValue", 0.2),
            absorbed: esm.setting("fDamageToArmorPercentage", 0.35),
            worst: [esm.setting("fDamageGunWeapCondBase", 0.66), esm.setting("fDamageMeleeWeapCondBase", 0.5)],
            broken: "cassé, à réparer".into(),
            stowed: HashMap::new(),
        }
    }
}

fn kept(worst: f32, sound: f32) -> f32 {
    worst + (1.0 - worst) * sound.clamp(0.0, 1.0)
}

/// Ce qu'une arme garde de ses dégâts dans cet état : tout jusqu'aux trois quarts, puis de moins en moins.
/// Les deux repères de la jauge du jeu, aux trois quarts pour une arme et à la moitié pour une tenue,
/// disent la même chose.
pub fn vigour(esm: &EsmContents, melee: bool, state: f32) -> f32 {
    let worst = match melee {
        true => esm.setting("fDamageMeleeWeapCondBase", 0.5),
        false => esm.setting("fDamageGunWeapCondBase", 0.66),
    };
    kept(worst, state / SOUND_WEAPON)
}

/// Ce qu'une tenue garde de son seuil : la moitié quand elle tombe en morceaux.
pub fn protection(state: f32) -> f32 {
    kept(0.5, state / SOUND_ARMOR)
}

/// Ce que l'état d'un objet fait à son prix : une arme à moitié usée en vaut à peine plus du tiers.
pub fn worth(state: f32) -> f32 {
    state.clamp(0.0, 1.0).powf(1.5)
}

/// Ce que regagne un objet quand on lui en sacrifie un autre dans l'état `spare`.
///
/// Un maître en Réparation n'en perd rien, un débutant la moitié. Approximation : le jeu n'a plus de plafond
/// lié à la compétence comme Fallout 3, mais son calcul exact n'est pas dans le plugin.
pub fn mended(state: f32, spare: f32, skill: f32) -> f32 {
    (state + spare * (0.5 + skill.clamp(0.0, 100.0) / 200.0)).min(1.0)
}

impl Machine {
    fn wears_out(&self, item: u32) -> bool {
        self.gear.made.health.contains_key(&item)
    }

    /// L'état de l'exemplaire dont le joueur se sert, de 0 à 1 ; `None` si cela ne s'use pas.
    pub fn condition(&self, item: u32) -> Option<f32> {
        self.wears_out(item).then(|| self.player.wear.get(&item).and_then(|w| w.first()).copied().unwrap_or(1.0))
    }

    /// L'état de chaque exemplaire du sac, celui dont on se sert d'abord.
    pub fn conditions(&self, item: u32) -> Vec<f32> {
        let count = self.player.inventory.get(&item).copied().unwrap_or(0).max(0) as usize;
        let mut all = self.player.wear.get(&item).cloned().unwrap_or_default();
        all.resize(count, 1.0);
        all
    }

    /// L'état de celui que l'on vendrait d'abord ; voir [`Machine::part_with`].
    pub fn spare_state(&self, item: u32) -> Option<f32> {
        self.wears_out(item).then(|| {
            let all = self.conditions(item);
            let used = self.player.weapon == item || self.player.worn.contains(&item);
            let from = usize::from(used && all.len() > 1);
            all[from..].iter().copied().fold(1.0, f32::min)
        })
    }

    fn set_conditions(&mut self, item: u32, mut states: Vec<f32>) {
        while states.last().is_some_and(|&state| state >= 1.0) {
            states.pop();
        }
        match states.is_empty() {
            true => _ = self.player.wear.remove(&item),
            false => _ = self.player.wear.insert(item, states),
        }
    }

    /// Le sac vient de recevoir `count` exemplaires neufs : le compte, lui, est déjà fait.
    pub(super) fn receive(&mut self, item: u32, count: i32, mut state: impl FnMut(u32) -> f32) {
        if count > 0 && self.wears_out(item) {
            let mut all = self.conditions(item);
            let first = all.len().saturating_sub(count as usize);
            for (rank, slot) in all[first..].iter_mut().enumerate() {
                *slot = state(rank as u32).clamp(0.0, 1.0);
            }
            self.set_conditions(item, all);
        }
    }

    /// `count` exemplaires vont quitter le sac : les plus abîmés de ceux de rechange d'abord. Rend leur état.
    pub(super) fn part_with(&mut self, item: u32, count: i32) -> Vec<f32> {
        if count <= 0 || !self.wears_out(item) {
            return Vec::new();
        }
        let mut all = self.conditions(item);
        let mut gone = Vec::new();
        for _ in 0..(count as usize).min(all.len()) {
            let used = self.player.weapon == item || self.player.worn.contains(&item);
            // Celui que l'on porte part le dernier.
            let from = usize::from(used && all.len() > 1);
            let worst = (from..all.len()).min_by(|&a, &b| all[a].total_cmp(&all[b])).unwrap_or(0);
            gone.push(all.remove(worst));
        }
        self.set_conditions(item, all);
        gone
    }

    /// On prend en main, ou sur soi, le meilleur de ses exemplaires.
    pub(super) fn pick_best(&mut self, item: u32) {
        let mut all = self.conditions(item);
        let best = (0..all.len()).max_by(|&a, &b| all[a].total_cmp(&all[b]).then(b.cmp(&a)));
        if let Some(best) = best.filter(|_| self.wears_out(item)) {
            all.swap(0, best);
            self.set_conditions(item, all);
        }
    }

    /// Il en a un qui n'est pas cassé.
    pub fn usable(&self, item: u32) -> bool {
        !self.wears_out(item) || self.conditions(item).iter().any(|&state| state > 0.0)
    }

    /// Une automatique usée tire moins vite : le plugin donne sa cadence par dixième d'état.
    pub fn cadence(&self, weapon: u32) -> f32 {
        let tenth = (self.condition(weapon).unwrap_or(1.0) * 10.0).ceil().max(1.0) as u32;
        self.settings.get(&format!("fweaponconditionrateoffire{tenth}")).copied().filter(|rate| *rate > 0.0).unwrap_or(1.0)
    }

    /// Ce que l'arme garde de ses dégâts dans son état.
    pub fn vigour(&self, weapon: u32) -> f32 {
        let melee = (1.0..=3.0).contains(&self.weapon_kind_of(weapon));
        let state = self.condition(weapon).unwrap_or(1.0);
        kept(self.gear.worst[usize::from(melee)], state / SOUND_WEAPON)
    }

    pub fn protection(&self, armor: u32) -> f32 {
        protection(self.condition(armor).unwrap_or(1.0))
    }

    /// Un tir ou un coup porté : l'arme s'use, et casse à la fin.
    pub fn wear_weapon(&mut self) {
        let weapon = self.player.weapon;
        self.wear_down(weapon, self.gear.per_shot);
    }

    /// Un coup reçu : chaque pièce portée paie sa part de ce que l'ensemble a retenu.
    pub fn wear_armor(&mut self, held_back: f32) {
        let threshold = |m: &Self, item: &u32| m.armor_specs.get(item).map_or(0.0, |spec| spec.1);
        let worn: Vec<u32> = self.player.worn.iter().copied().filter(|item| threshold(self, item) > 0.0).collect();
        let whole: f32 = worn.iter().map(|item| threshold(self, item)).sum();
        for item in worn {
            let share = threshold(self, &item) / whole;
            self.wear_down(item, held_back * self.gear.absorbed * share);
        }
    }

    fn wear_down(&mut self, item: u32, points: f32) {
        let Some(&whole) = self.gear.made.health.get(&item) else { return };
        if points.is_finite() && points > 0.0 {
            let state = self.condition(item).unwrap_or(1.0);
            self.set_condition(item, state - points / whole);
        }
    }

    /// Change l'état de l'exemplaire dont on se sert. Cassé, il ne se porte plus.
    pub(super) fn set_condition(&mut self, item: u32, state: f32) {
        let mut all = self.conditions(item);
        if !self.wears_out(item) || all.is_empty() {
            return;
        }
        all[0] = state.clamp(0.0, 1.0);
        let broken = all[0] <= 0.0;
        self.set_conditions(item, all);
        if !broken {
            return;
        }
        if self.player.weapon == item {
            self.equip_weapon(0);
        } else if self.player.worn.contains(&item) {
            self.take_off(item);
        } else {
            return;
        }
        let name = self.names.get(&item).cloned().unwrap_or_default();
        self.effects.push(Effect::Message(format!("{name} : {}.", self.gear.broken)));
    }

    /// Ce qui peut réparer cet objet, dans le sac : la chose, et l'état de chaque exemplaire.
    pub fn spares_for(&self, item: u32) -> Vec<(u32, f32)> {
        let listed = self.gear.made.mends.get(&item).and_then(|list| self.gear.lists.get(list));
        let mut kinds: Vec<u32> = listed.into_iter().flatten().copied().filter(|&other| other != item).collect();
        kinds.insert(0, item);
        kinds.sort_unstable();
        kinds.dedup();
        let mut out = Vec::new();
        for kind in kinds {
            // Ni l'objet lui-même, ni ce que l'on a sur soi.
            let kept = kind == item || self.player.weapon == kind || self.player.worn.contains(&kind);
            let states = self.conditions(kind).into_iter().skip(usize::from(kept));
            out.extend(states.map(|state| (kind, state)));
        }
        out
    }

    /// Sacrifie un exemplaire de `spare`, dans cet état, pour réparer `item`.
    pub fn repair(&mut self, item: u32, spare: u32, state: f32, skill: f32) -> bool {
        let Some(before) = self.condition(item).filter(|&state| state < 1.0) else { return false };
        if !self.spares_for(item).contains(&(spare, state)) {
            return false;
        }
        let kept = usize::from(spare == item || self.player.weapon == spare || self.player.worn.contains(&spare));
        let mut all = self.conditions(spare);
        let Some(at) = all.iter().skip(kept).position(|&other| other == state) else { return false };
        all.remove(at + kept);
        // Le compte d'abord, l'état ensuite : `give` retirerait de lui-même le plus abîmé.
        self.give(spare, -1);
        self.set_conditions(spare, all);
        self.set_condition(item, mended(before, state, skill));
        self.tally(feats::stat::REPAIRED, 1.0);
        true
    }

    /// Un marchand remet l'objet à neuf.
    pub fn renovate(&mut self, item: u32) {
        self.set_condition(item, 1.0);
    }

    /// Reprend les derniers états déposés, puis ceux du plugin s'il en manque.
    pub(super) fn receive_from(&mut self, holder: u32, item: u32, count: i32) {
        let made = self.gear.made.clone();
        let stored = self.gear.stowed.get_mut(&holder).and_then(|bag| bag.get_mut(&item));
        // Retirer aussi les états qu'un script a pu laisser pour un objet qui ne s'use pas.
        let mut left = stored.map(|v| v.split_off(v.len().saturating_sub(count as usize))).unwrap_or_default();
        self.receive(item, count, |rank| left.pop().unwrap_or_else(|| made.found(holder, item, rank)));
    }

    /// Le même, sans y toucher : pour l'afficher.
    pub fn state_held(&self, holder: u32, item: u32) -> Option<f32> {
        let left = self.gear.stowed.get(&holder).and_then(|bag| bag.get(&item)).and_then(|states| states.last().copied());
        self.wears_out(item).then(|| left.unwrap_or_else(|| self.gear.made.found(holder, item, 0)))
    }

    pub(super) fn leave_in(&mut self, holder: u32, item: u32, states: Vec<f32>) {
        if !states.is_empty() {
            self.gear.stowed.entry(holder).or_default().entry(item).or_default().extend(states);
        }
    }

    pub(super) fn call_wear(&mut self, func: Func, on: u32, values: &[Value]) -> Value {
        let amount = values.first().map_or(0.0, |v| v.number()) / 100.0;
        let weapon = self.player.weapon;
        match func {
            // L'état de l'arme tenue, en pour cent. Mains nues, cent : rendre 0 ferait croire au script
            // `VCGTutorialSCRIPT` que l'arme est cassée, et il ouvrirait le tutoriel de réparation dès le lit
            // de Doc Mitchell.
            Func::GetWeaponHealthPerc => {
                let own = on == self.player_form;
                return Value::Number(if own { (self.condition(weapon).unwrap_or(1.0) * 100.0).round() } else { 100.0 });
            }
            Func::SetWeaponHealthPerc if on == self.player_form => self.set_condition(weapon, amount),
            Func::ModWeaponHealthPerc if on == self.player_form => {
                let state = self.condition(weapon).unwrap_or(1.0);
                self.set_condition(weapon, state + amount);
            }
            _ => {}
        }
        Value::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUN: u32 = 5;
    const TWIN: u32 = 6;
    const VEST: u32 = 7;

    fn armed() -> Machine {
        let mut esm = EsmContents::default();
        esm.weapons.insert(GUN, esm::Weapon { anim_type: 4, damage: 10.0, ..Default::default() });
        esm.weapons.insert(TWIN, esm::Weapon { anim_type: 4, damage: 10.0, ..Default::default() });
        esm.armors.insert(VEST, esm::Armor { slots: 4, threshold: 10.0, ..Default::default() });
        for item in [GUN, TWIN, VEST] {
            esm.durability.health.insert(item, 100.0);
            esm.names.insert(item, format!("Objet {item}"));
        }
        esm.durability.mends.insert(GUN, 90);
        esm.form_lists.insert(90, vec![GUN, TWIN]);
        let mut m = Machine::load(&esm);
        m.player_form = 0x14;
        m
    }

    #[test]
    fn taking_a_stack_consumes_its_stored_states_even_if_it_never_wears_out() {
        let mut m = armed();
        let (chest, ammo) = (100, 8);
        assert!(m.content(chest, &[]).is_empty());
        m.stow(chest, ammo, 200);
        m.leave_in(chest, ammo, vec![0.4, 0.6, 0.8]);
        assert_eq!(m.take_from(chest, ammo, 2), 2);
        assert_eq!(m.gear.stowed[&chest][&ammo], [0.4]);
        assert_eq!(m.take_from(chest, ammo, 300), 198);
        assert!(m.gear.stowed[&chest][&ammo].is_empty());
        assert_eq!(m.spare_state(ammo), None);
        assert!(!m.player.wear.contains_key(&ammo));

        m.stow(chest, GUN, 2);
        m.leave_in(chest, GUN, vec![0.25, 0.75]);
        assert_eq!(m.take_from(chest, GUN, 2), 2);
        m.equip_weapon(GUN);
        assert_eq!(m.conditions(GUN), [0.75, 0.25]);
        assert_eq!(m.spare_state(GUN), Some(0.25));
    }

    #[test]
    fn a_weapon_wears_with_each_shot_until_it_breaks() {
        let mut m = armed();
        m.give(GUN, 1);
        m.equip_weapon(GUN);
        assert_eq!((m.condition(GUN), m.vigour(GUN)), (Some(1.0), 1.0));
        for _ in 0..250 {
            m.wear_weapon();
        }
        assert!((m.condition(GUN).unwrap() - 0.5).abs() < 1e-3, "un cinquième de point par tir");
        assert!(m.vigour(GUN) < 1.0 && m.vigour(GUN) > 0.66);
        assert_eq!(m.call_wear(Func::GetWeaponHealthPerc, 0x14, &[]).number(), 50.0);
        m.call_wear(Func::ModWeaponHealthPerc, 0x14, &[Value::Number(-100.0)]);
        assert_eq!(m.player().weapon, 0, "cassée, elle quitte la main");
        assert!(!m.usable(GUN));
    }

    #[test]
    fn a_spare_mends_what_is_in_hand_and_the_best_one_is_used() {
        let mut m = armed();
        m.give(GUN, 1);
        m.receive(GUN, 1, |_| 0.4);
        m.give(GUN, 1);
        m.receive(GUN, 1, |_| 0.2);
        m.give(TWIN, 1);
        m.receive(TWIN, 1, |_| 0.3);
        assert_eq!(m.conditions(GUN), [0.4, 0.2]);
        m.equip_weapon(GUN);
        assert_eq!(m.spares_for(GUN), [(GUN, 0.2), (TWIN, 0.3)]);
        assert!(m.repair(GUN, TWIN, 0.3, 100.0));
        assert!((m.condition(GUN).unwrap() - 0.7).abs() < 1e-5);
        assert_eq!(m.player().inventory.get(&TWIN), None);
        assert!(m.repair(GUN, GUN, 0.2, 0.0));
        assert!((m.condition(GUN).unwrap() - 0.8).abs() < 1e-5, "un débutant perd la moitié");
        assert_eq!(m.conditions(GUN).len(), 1);
        assert!(!m.repair(GUN, GUN, 0.2, 0.0), "plus rien à sacrifier");
        m.give(GUN, 1);
        assert_eq!(m.conditions(GUN)[1], 1.0, "un exemplaire neuf");
        m.pick_best(GUN);
        assert_eq!(m.condition(GUN), Some(1.0));
    }

    #[test]
    fn armour_pays_for_what_it_stops_and_comes_back_as_it_was_left() {
        let mut m = armed();
        m.give(VEST, 1);
        m.wear(VEST);
        assert_eq!(m.player_threshold(), 10.0);
        m.wear_armor(100.0);
        assert!((m.condition(VEST).unwrap() - 0.65).abs() < 1e-5);
        assert_eq!(m.player_threshold(), 10.0, "elle tient bon jusqu'à la moitié");
        m.wear_armor(100.0);
        assert!(m.player_threshold() < 10.0);
        let left = m.condition(VEST).unwrap();
        m.put_into(0x99, VEST, 1);
        assert_eq!(m.state_held(0x99, VEST), Some(left));
        m.take_from(0x99, VEST, 1);
        assert_eq!(m.condition(VEST), Some(left));
    }
}
