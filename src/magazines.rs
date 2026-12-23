//! Les chargeurs des habitants : un tir les vide, et il faut les remplir.
//!
//! Chaque arme dit combien elle tient de coups (`WEAP` `DATA`+14), par quel geste on la recharge
//! (`DNAM`+15) et en combien de temps (`DNAM`+92). Les munitions, elles, ne comptent que pour les armes
//! qui le demandent (`DNAM`+56, bit 1, « NPCs Use Ammo ») : lance-grenades, fusil lance-grenades,
//! dynamite. Un garde ne manque jamais de balles de 9 mm.

use crate::App;
use std::collections::{HashMap, HashSet};

/// Un rechargement en cours.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Loading {
    /// Le temps que dure encore le geste du moment.
    left: f32,
    /// Il a ouvert l'arme.
    open: bool,
    /// Combien de fois il lui reste à recharger : une fois par cartouche pour un fusil à pompe.
    rounds: u32,
}

#[derive(Debug, Clone, PartialEq)]
struct Magazine {
    weapon: u32,
    /// Combien de cartouches de son inventaire il peut tirer avant de recharger.
    left: u32,
    loading: Option<Loading>,
}

/// Le geste qui vient, dans un rechargement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Move {
    Open,
    Load { more: bool },
}

impl Magazine {
    /// Laisse passer le temps, et dit quel geste commencer.
    fn step(&mut self, dt: f32) -> Option<Move> {
        let loading = self.loading.as_mut()?;
        loading.left -= dt;
        if loading.left > 0.0 {
            return None;
        }
        if !loading.open {
            loading.open = true;
            return Some(Move::Open);
        }
        if loading.rounds > 0 {
            loading.rounds -= 1;
            return Some(Move::Load { more: loading.rounds > 0 });
        }
        self.loading = None;
        None
    }

    fn lasts(&mut self, time: f32) {
        if let Some(loading) = &mut self.loading {
            loading.left = time;
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Magazines {
    held: HashMap<u32, Magazine>,
    /// Les armes dont chacun n'a plus de munitions.
    pub(crate) dry: HashSet<(u32, u32)>,
}

impl Magazines {
    /// Il a une main dans son chargeur.
    pub(crate) fn loading(&self, actor: u32) -> bool {
        self.held.get(&actor).is_some_and(|m| m.loading.is_some())
    }

    /// Hors du combat, chacun a le temps de remplir son arme.
    pub(crate) fn forget(&mut self, still: &HashSet<u32>) {
        self.held.retain(|actor, _| still.contains(actor));
    }
}

/// Les rechargements cartouche par cartouche (`ReloadX`, `ReloadY` et `ReloadZ`, 20 à 22) : le .357, les
/// fusils à pompe et les carabines à levier. Leur durée dans le plugin est celle d'une cartouche :
/// 0,63 s pour le .357, 0,47 s pour le fusil à pompe de chasse.
pub(crate) fn one_by_one(code: u8) -> bool {
    (20..=22).contains(&code)
}

impl App {
    /// Prépare l'arme que tient `actor`, et fait avancer son rechargement. Rend `true` s'il peut tirer.
    pub(crate) fn tick_magazine(&mut self, actor: u32, weapon: u32, dt: f32) -> bool {
        let contents = self.scene.contents.clone();
        let Some(record) = contents.weapons.get(&weapon).filter(|w| w.clip > 0) else {
            self.hostiles.magazines.held.remove(&actor);
            return true;
        };
        if self.hostiles.magazines.held.get(&actor).is_none_or(|m| m.weapon != weapon) {
            let left = self.supply(actor, weapon, record.clip);
            self.hostiles.magazines.held.insert(actor, Magazine { weapon, left, loading: None });
            if left < record.ammo_use.max(1) {
                self.run_dry(actor, weapon);
                return false;
            }
        }
        let Some(magazine) = self.hostiles.magazines.held.get_mut(&actor) else { return true };
        if let Some(step) = magazine.step(dt) {
            let time = self.scene.cast_here().and_then(|cast| match step {
                Move::Open => cast.open_breech(actor),
                Move::Load { more } => cast.load(actor, more),
            });
            let time = time.unwrap_or(if step == Move::Open { 0.0 } else { record.reload_time.max(0.5) });
            if let Some(magazine) = self.hostiles.magazines.held.get_mut(&actor) {
                magazine.lasts(time);
            }
        }
        !self.hostiles.magazines.loading(actor)
    }

    /// Retirer les cartouches au départ du tir, jamais en préparant l'arme.
    /// Le contenu du sac survit aux fins de combat et aux sauvegardes, le chargeur non.
    pub(crate) fn take_rounds(&mut self, actor: u32, weapon: u32) -> bool {
        let Some(record) = self.scene.contents.weapons.get(&weapon) else { return true };
        let (needed, ammo) = (record.ammo_use.max(1), record.ammo);
        if record.clip > 0 && self.hostiles.magazines.held.get(&actor).is_none_or(|m| {
            m.weapon != weapon || m.loading.is_some() || m.left < needed
        }) {
            return false;
        }
        if !record.spends_ammo || ammo == 0 {
            return true;
        }
        // Le tirage initial du sac a eu lieu au chargement, sauf pour les armes sans chargeur.
        let held = if record.clip == 0 {
            self.supply(actor, weapon, needed)
        } else {
            self.scene.machine.content(actor, &[]).get(&ammo).copied().unwrap_or(0).max(0) as u32
        };
        if held < needed {
            self.run_dry(actor, weapon);
            return false;
        }
        self.scene.machine.use_up(actor, &[], ammo, 0, needed as i32);
        true
    }

    /// Un tir vient de partir, dont le geste dure `recoil` : l'arme vide se recharge à sa suite.
    pub(crate) fn after_shot(&mut self, actor: u32, weapon: u32, recoil: f32) {
        let contents = self.scene.contents.clone();
        let Some(record) = contents.weapons.get(&weapon) else { return };
        let Some(magazine) = self.hostiles.magazines.held.get_mut(&actor) else { return };
        magazine.left = magazine.left.saturating_sub(record.ammo_use.max(1));
        if magazine.left >= record.ammo_use.max(1) {
            return;
        }
        // Le fond du chargeur est déjà compris dans le total porté.
        let total = self.supply(actor, weapon, record.clip);
        if total < record.ammo_use.max(1) {
            return self.run_dry(actor, weapon);
        }
        let Some(magazine) = self.hostiles.magazines.held.get_mut(&actor) else { return };
        let found = total - magazine.left;
        magazine.left = total;
        println!("[Combat] {actor:08X} recharge ({found} coups).");
        let rounds = if one_by_one(record.reload_anim) { found } else { 1 };
        magazine.loading = Some(Loading { left: recoil, open: false, rounds });
    }

    /// Ce que cet habitant trouve sur lui pour charger son arme, `wanted` coups au plus.
    fn supply(&mut self, actor: u32, weapon: u32, wanted: u32) -> u32 {
        let contents = &self.scene.contents;
        let Some(record) = contents.weapons.get(&weapon).filter(|w| w.spends_ammo && w.ammo != 0) else { return wanted };
        let base = self.scene.machine.base_of(actor);
        let Some(owner) = contents.resolved_actor(base) else { return 0 };
        // Le même tirage que celui qui lui a mis cette arme en main.
        let dealt = owner.inventory.iter().flat_map(|&item| contents.unroll_item(item, actor));
        let dealt = dealt.filter(|&item| item == record.ammo).count() as i32;
        let held = self.scene.machine.carried(actor, &owner.stock, record.ammo, dealt);
        wanted.min(held.max(0) as u32)
    }

    /// Plus rien à tirer : il prendra une autre arme, ou ses poings.
    fn run_dry(&mut self, actor: u32, weapon: u32) {
        println!("[Combat] {actor:08X} n'a plus de munitions.");
        self.hostiles.magazines.dry.insert((actor, weapon));
        self.hostiles.magazines.held.remove(&actor);
        self.rearm(actor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOOTER: u32 = 0x701;
    const GUN: u32 = 0x702;
    const AMMO: u32 = 0x703;

    fn armed(stock: i32, clip: u32, ammo_use: u32, finite: bool) -> App {
        use crate::formats::esm::{Actor, EsmContents, Weapon};
        let mut data = EsmContents::default();
        data.bases.insert(SHOOTER, 0x704);
        let stock = if stock > 0 { vec![(AMMO, stock)] } else { Vec::new() };
        data.actors.insert(0x704, Actor { stock, ..Default::default() });
        data.weapons.insert(GUN, Weapon { ammo: AMMO, clip, ammo_use, spends_ammo: finite, ..Default::default() });
        let mut app = App::new(crate::Options::default());
        app.scene.machine = crate::game::script::Machine::load(&data);
        app.scene.contents = std::sync::Arc::new(data);
        app
    }

    fn remaining(app: &mut App) -> i32 {
        app.scene.machine.content(SHOOTER, &[]).get(&AMMO).copied().unwrap_or(0)
    }

    #[test]
    fn ammunition_survives_the_fight_and_the_save_except_for_shots_fired() {
        let mut app = armed(5, 5, 1, true);
        assert!(app.tick_magazine(SHOOTER, GUN, 0.));
        assert_eq!(remaining(&mut app), 5, "préparer l'arme ne tire rien");
        assert!(app.take_rounds(SHOOTER, GUN));
        app.after_shot(SHOOTER, GUN, 0.);
        let saved = serde_json::to_string(&app.scene.machine.snapshot()).unwrap();
        app.hostiles.magazines.forget(&HashSet::new());
        assert_eq!(remaining(&mut app), 4);
        assert!(app.tick_magazine(SHOOTER, GUN, 0.));
        assert_eq!(remaining(&mut app), 4);
        app.hostiles.magazines.forget(&HashSet::new());
        app.scene.machine = crate::game::script::Machine::load(&app.scene.contents);
        app.scene.machine.restore(serde_json::from_str(&saved).unwrap());
        assert!(app.tick_magazine(SHOOTER, GUN, 0.));
        assert_eq!(app.hostiles.magazines.held[&SHOOTER].left, 4);
        assert_eq!(app.scene.machine.take_from(SHOOTER, AMMO, 99), 4);
        assert!(!app.take_rounds(SHOOTER, GUN), "le sac a été vidé");
    }

    #[test]
    fn a_short_stack_never_pays_for_a_whole_shot() {
        let mut app = armed(1, 3, 2, true);
        assert!(!app.tick_magazine(SHOOTER, GUN, 0.));
        assert!(app.hostiles.magazines.dry.contains(&(SHOOTER, GUN)));
        assert_eq!(remaining(&mut app), 1);
    }

    #[test]
    fn a_partial_reload_counts_the_round_already_in_the_gun_once() {
        let mut app = armed(5, 3, 2, true);
        assert!(app.tick_magazine(SHOOTER, GUN, 0.));
        assert!(app.take_rounds(SHOOTER, GUN));
        app.after_shot(SHOOTER, GUN, 0.);
        assert_eq!(remaining(&mut app), 3);
        assert!(!app.take_rounds(SHOOTER, GUN), "il recharge");
        assert!(!app.tick_magazine(SHOOTER, GUN, 1.));
        assert!(!app.tick_magazine(SHOOTER, GUN, 1.));
        assert!(app.tick_magazine(SHOOTER, GUN, 1.));
        assert!(app.take_rounds(SHOOTER, GUN));
        app.after_shot(SHOOTER, GUN, 0.);
        assert!(app.hostiles.magazines.dry.contains(&(SHOOTER, GUN)));
        assert_eq!(remaining(&mut app), 1);
    }

    #[test]
    fn a_clipless_weapon_still_uses_its_finite_supply() {
        let mut app = armed(2, 0, 2, true);
        assert!(app.tick_magazine(SHOOTER, GUN, 0.));
        assert!(app.take_rounds(SHOOTER, GUN));
        app.after_shot(SHOOTER, GUN, 0.);
        assert_eq!(remaining(&mut app), 0);
        assert!(!app.take_rounds(SHOOTER, GUN));
        assert!(app.hostiles.magazines.dry.contains(&(SHOOTER, GUN)));
    }

    #[test]
    fn unlimited_rounds_still_need_a_reload() {
        let mut app = armed(0, 1, 1, false);
        assert!(app.tick_magazine(SHOOTER, GUN, 0.));
        assert!(app.take_rounds(SHOOTER, GUN));
        app.after_shot(SHOOTER, GUN, 0.);
        assert!(app.hostiles.magazines.loading(SHOOTER));
        assert!(!app.hostiles.magazines.dry.contains(&(SHOOTER, GUN)));
    }

    #[test]
    fn a_pump_gun_is_fed_shell_by_shell() {
        let loading = Loading { left: 0.4, open: false, rounds: 2 };
        let mut gun = Magazine { weapon: 1, left: 0, loading: Some(loading) };
        assert_eq!(gun.step(0.3), None, "le recul d'abord");
        assert_eq!(gun.step(0.2), Some(Move::Open));
        gun.lasts(1.0);
        assert_eq!(gun.step(0.5), None);
        assert_eq!(gun.step(0.6), Some(Move::Load { more: true }));
        gun.lasts(0.5);
        assert_eq!(gun.step(0.6), Some(Move::Load { more: false }));
        gun.lasts(0.5);
        assert!(gun.loading.is_some());
        assert_eq!((gun.step(0.6), gun.loading), (None, None));
    }

    #[test]
    fn a_weapon_is_refilled_once_the_fight_is_over() {
        let mut magazines = Magazines::default();
        magazines.held.insert(3, Magazine { weapon: 1, left: 0, loading: Some(Loading { left: 1.0, open: true, rounds: 0 }) });
        assert!(magazines.loading(3) && !magazines.loading(4));
        magazines.forget(&HashSet::from([4]));
        assert!(!magazines.loading(3));
    }

    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_guns_know_their_clip_and_whether_rounds_run_out() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let gun = |name: &str| &esm.weapons[&esm.forms_by_name[name]];
        assert_eq!((gun("weapnv9mmpistol").clip, gun("weapnv9mmpistol").spends_ammo), (13, false));
        assert!(gun("weapnvgrenaderifle").spends_ammo);
        assert!(one_by_one(gun("weapnvhuntingshotgun").reload_anim) && !one_by_one(gun("weapnvvarmintrifle").reload_anim));
    }
}
