//! Les membres arrachés : quand un coup tranche, quand il fait éclater.
//!
//! Un membre à bout ne cède que sur un mort : le coup fatal, ou ceux qui suivent. Chacun a sa réserve
//! (`BPND`, un cinquième des PV pour une tête d'homme) ; vidée, le membre éclate selon la chance que
//! le plugin lui donne, ou se tranche une fois sur deux (`iCombatDismemberPartChance`). L'arme peut
//! imposer l'un ou l'autre, ou l'interdire. L'atout « Carnage sanglant » s'en prend même aux membres
//! encore valides, et au tronc.
//!
//! Le tronc d'un homme n'éclaterait autrement qu'une fois sur deux au moindre coup de grâce, ce que le
//! jeu ne fait pas : il faut ici un coup qui vaille à lui seul tous les PV de la victime.

use super::limbs::LIMBS;
use super::{Machine, point};
use crate::formats::esm::vats::Part;
use crate::game::display::Dismemberment;

/// Les membres perdus, un bit par `Part::kind`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Wounds {
    /// Ceux que plus rien ne tient au corps.
    pub severed: u16,
    /// Parmi eux, ceux dont il ne reste que des lambeaux.
    pub gone: u16,
}

impl Wounds {
    pub fn has(self, kind: u8) -> bool {
        kind < 16 && self.severed & (1 << kind) != 0
    }

    pub fn lost(self, kind: u8) -> bool {
        kind < 16 && self.gone & (1 << kind) != 0
    }

    pub fn lose(&mut self, kind: u8, burst: bool) {
        self.severed |= 1 << kind;
        if burst {
            self.gone |= 1 << kind;
        }
    }
}

impl Machine {
    pub fn set_dismemberment(&mut self, mode: Dismemberment) {
        self.combat.dismemberment = mode;
    }

    /// Ce qu'il manque à ce mort.
    pub fn wounds(&self, who: u32) -> Wounds {
        self.ledger.maimed.get(&who).copied().unwrap_or_default()
    }

    /// Ceux à qui il manque quelque chose.
    pub fn maimed(&self) -> impl Iterator<Item = (u32, Wounds)> + '_ {
        self.ledger.maimed.iter().map(|(&who, &wounds)| (who, wounds))
    }

    /// Le coup vient de porter sur ce membre de `who`, que `hit` a peut-être tué.
    pub fn maim(&mut self, who: u32, parts: &[Part], part: &Part, weapon: u32) {
        let blow = self.combat.blow;
        if self.rend(who, parts, part, blow, weapon) {
            self.tally(super::feats::stat::DISMEMBERED, 1.0);
        }
    }

    /// Un coup sur quelqu'un qui était déjà mort. `force` : voir [`Machine::hit_with`].
    pub fn desecrate(&mut self, who: u32, parts: &[Part], part: &Part, weapon: u32, force: f32) {
        let base = self.combat.damage.get(&weapon).map_or(0., |d| d.base) * self.weapon_skill_factor(weapon) + self.brawn(weapon);
        let blow = self.through_perks(point::WEAPON_DAMAGE, base, weapon, who) * force;
        if self.rend(who, parts, part, blow, weapon) {
            self.tally(super::feats::stat::DISMEMBERED, 1.0);
        }
    }

    /// Rend `true` si un membre s'est détaché.
    fn rend(&mut self, who: u32, parts: &[Part], part: &Part, blow: f32, weapon: u32) -> bool {
        if who == self.player_form || part.kind > 13 || !blow.is_finite() || blow <= 0. || !self.is_dead(who) {
            return false;
        }
        let mut wounds = self.wounds(who);
        let Some(hp) = self.max_health(who).filter(|&hp| hp > 0. && !wounds.lost(part.kind)) else { return false };
        let mut spent = blow >= hp * f32::from(part.health.max(1)) / 100.;
        if LIMBS.contains(&u32::from(part.value)) && part.health > 0 {
            let limbs = self.combat.limbs.entry(who).or_insert([100.; 7]);
            let left = &mut limbs[(u32::from(part.value) - LIMBS.start()) as usize];
            *left = (*left - 100. * blow / (hp * f32::from(part.health) / 100.)).clamp(0., 100.);
            spent = *left <= 0.;
        }
        let bloody = self.player.perks.get(&self.combat.bloody).is_some_and(|&rank| rank > 0);
        let on_hit = self.combat.damage.get(&weapon).map_or(0, |d| d.on_hit);
        // Une arme qui impose une coupe ou un éclatement garde sa spécialité.
        // « Toutes armes » lève seulement l'interdiction explicite du mode 3.
        let on_hit = match (self.combat.dismemberment, on_hit) {
            (Dismemberment::Off, _) => return false,
            (Dismemberment::AllWeapons, 3) => 0,
            _ => on_hit,
        };
        let bursts = part.gore.explodable && matches!(on_hit, 0 | 2);
        // Un membre déjà à terre peut encore éclater.
        let severs = part.gore.severable && !wounds.has(part.kind) && matches!(on_hit, 0 | 1);
        let set = |name: &str, default: f32| self.settings.get(name).copied().unwrap_or(default);
        let (burst, sever) = match (part.kind, spent, bloody) {
            (0, _, true) => (set("imesstorsoexplodechance", 10.), 0.),
            (0, _, false) if blow >= hp => (f32::from(part.gore.burst), 0.),
            (0, ..) => return false,
            (_, true, true) => (
                f32::from(part.gore.burst) + set("imesscrippledlimbexplodebonus", 25.),
                set("icombatdismemberpartchance", 50.),
            ),
            (_, true, false) => (f32::from(part.gore.burst), set("icombatdismemberpartchance", 50.)),
            (_, false, true) => (set("imessintactlimbexplodebonus", 25.), set("imessintactlimbdismemberchance", 15.)),
            (_, false, false) => return false,
        };
        let burst = bursts && self.rng.percent() < burst;
        if !burst && !(severs && self.rng.percent() < sever) {
            return false;
        }
        wounds.lose(part.kind, burst);
        if part.kind == 0 {
            // Le tronc parti, plus rien ne tient à rien.
            for limb in parts.iter().filter(|p| p.kind <= 13 && p.gore.severable) {
                wounds.lose(limb.kind, false);
            }
        }
        println!("[Combat] {who:08X} : {} {}.", part.name, if burst { "éclate" } else { "arraché" });
        self.ledger.maimed.insert(who, wounds);
        true
    }

    /// La console donne le coup de grâce. Une erreur de numéro ne doit tuer personne.
    pub fn tear(&mut self, who: u32, here: u32, parts: &[Part], kind: u8, burst: bool) -> Result<(), String> {
        if who == self.player_form {
            return Err("Cette commande ne s'applique pas au joueur.".into());
        }
        if self.max_health(who).is_none() || !self.is_present(who) || !self.is_at(who, here) || self.is_veiled(who) {
            return Err(format!("Aucun personnage {who:08X} dans ce lieu."));
        }
        if kind > 13 || !parts.iter().any(|p| p.kind == kind) {
            return Err(format!("{who:08X} n'a pas de membre {kind}."));
        }
        if !self.is_dead(who) {
            if self.is_essential(who) {
                return Err(format!("{who:08X} est essentiel et ne peut pas mourir."));
            }
            self.slay(who);
            if !self.is_dead(who) {
                return Err(format!("{who:08X} est encore en vie."));
            }
        }
        let mut wounds = self.wounds(who);
        wounds.lose(kind, burst);
        if kind == 0 {
            parts.iter().filter(|p| p.kind <= 13 && p.gore.severable).for_each(|p| wounds.lose(p.kind, false));
        }
        self.ledger.maimed.insert(who, wounds);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::vats::HUMANOID;

    const WHO: u32 = 0xaaa;

    fn scene(essential: bool) -> Machine {
        use crate::formats::esm::{Actor, ActorStats, EsmContents};
        let mut esm = EsmContents::default();
        esm.bases.insert(WHO, 0xbbb);
        let stats = ActorStats { base_health: 35, endurance: 1, ..Default::default() };
        esm.actors.insert(0xbbb, Actor { essential, stats: Some(stats), ..Default::default() });
        Machine::load(&esm)
    }

    #[test]
    fn the_console_checks_the_actor_and_limb_before_killing() {
        let parts = [Part { kind: 1, ..Default::default() }];
        let mut m = scene(false);
        assert!(m.tear(WHO, 0, &parts, 5, false).is_err());
        assert!(m.tear(m.player_form(), 0, &parts, 1, true).is_err());
        assert!(m.tear(0x123, 0, &parts, 1, true).is_err());
        m.show(WHO, false);
        assert!(m.tear(WHO, 0, &parts, 1, true).is_err());
        m.show(WHO, true);
        m.post(WHO, crate::formats::esm::Standing { place: 42, position: [0.; 3], yaw: 0. });
        assert!(m.tear(WHO, 0, &parts, 1, true).is_err());
        assert_eq!(m.health_left(WHO), 35.);
        assert!(m.combat.dealt.is_empty() && m.maimed().next().is_none());
    }

    #[test]
    fn the_console_leaves_an_essential_actor_untouched() {
        let mut m = scene(true);
        let parts = [Part { kind: 1, ..Default::default() }];
        assert!(m.tear(WHO, 0, &parts, 1, true).is_err());
        assert_eq!(m.health_left(WHO), 35.);
        assert!(m.combat.dealt.is_empty() && m.maimed().next().is_none());
    }

    #[test]
    fn the_console_can_sever_then_burst_a_limb_without_a_second_kill() {
        let mut m = scene(false);
        let parts = [Part { kind: 1, ..Default::default() }];
        m.tear(WHO, 0, &parts, 1, false).unwrap();
        assert!(m.is_dead(WHO) && m.wounds(WHO).has(1) && !m.wounds(WHO).lost(1));
        m.drain_effects();
        m.tear(WHO, 0, &parts, 1, true).unwrap();
        assert!(m.wounds(WHO).lost(1) && m.drain_effects().is_empty());
    }

    #[test]
    fn a_limb_burst_is_a_limb_lost() {
        let mut wounds = Wounds::default();
        wounds.lose(3, false);
        assert!(wounds.has(3) && !wounds.lost(3) && !wounds.has(5));
        wounds.lose(3, true);
        assert!(wounds.lost(3));
        assert!(!wounds.has(200));
    }

    /// Un bandit des Vipers et un pistolet : la règle du jeu, comptée. Un fusil à pompe, lui, ne sait
    /// que faire éclater, et une machette que trancher : c'est `DNAM`+52 qui le dit.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_corpses_lose_limbs_as_often_as_the_plugin_says() {
        const VIPER: u32 = 0x0015_F94F;
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let parts = &esm.body_parts[&HUMANOID];
        let of = |kind: u8| parts.iter().find(|part| part.kind == kind).unwrap();
        let [gun, pump] = ["weapnv9mmpistol", "weapnvhuntingshotgun"].map(|name| esm.forms_by_name[name]);
        assert_eq!([gun, pump].map(|gun| esm.weapons[&gun].on_hit), [0, 2]);
        let mut m = Machine::load(&esm);
        // Vivant, rien ne part.
        m.desecrate(VIPER, parts, of(1), gun, 50.0);
        assert_eq!(m.wounds(VIPER), Wounds::default());
        m.slay(VIPER);
        // Un coup trop faible n'estropie pas un mort.
        m.desecrate(VIPER, parts, of(3), gun, 1e-4);
        assert_eq!(m.wounds(VIPER), Wounds::default());
        let mut count = |gun: u32| {
            let (mut torn, mut burst) = (0, 0);
            for _ in 0..2_000 {
                m.ledger.maimed.clear();
                m.combat.limbs.clear();
                m.desecrate(VIPER, parts, of(1), gun, 50.0);
                torn += u32::from(m.wounds(VIPER).has(1));
                burst += u32::from(m.wounds(VIPER).lost(1));
            }
            (torn, burst)
        };
        let (torn, burst) = count(gun);
        let pumped = count(pump);
        assert_eq!(pumped.0, pumped.1);
        // 30 % d'éclater, puis une chance sur deux d'être arrachée.
        assert!((540..=660).contains(&burst), "{burst}");
        assert!((1_220..=1_380).contains(&torn), "{torn}");
        // Revenu à la vie, il est entier.
        m.resurrect(VIPER);
        assert_eq!(m.wounds(VIPER), Wounds::default());
    }

    #[test]
    fn mode_only_relaxes_the_weapons_explicit_veto() {
        use crate::formats::esm::{Actor, ActorStats, EsmContents, Weapon, vats::Gore};
        let (who, gun) = (0xaaa, 0xccc);
        let mut esm = EsmContents::default();
        esm.bases.insert(who, 0xbbb);
        esm.actors.insert(0xbbb, Actor { stats: Some(ActorStats { base_health: 25, ..Default::default() }), ..Default::default() });
        let head = Part {
            kind: 1, value: 25, health: 20, gore: Gore { explodable: true, burst: 100, ..Default::default() }, ..Default::default()
        };
        for (on_hit, mode, expected) in [
            (3, Dismemberment::ByWeapon, false),
            (3, Dismemberment::AllWeapons, true),
            (0, Dismemberment::Off, false),
            (0, Dismemberment::ByWeapon, true),
            (1, Dismemberment::AllWeapons, false), // Pas d'éclatement sur une arme tranchante.
            (2, Dismemberment::AllWeapons, true),
        ] {
            esm.weapons.insert(gun, Weapon { damage: 80.0, on_hit, ..Default::default() });
            let mut m = Machine::load(&esm);
            m.set_dismemberment(mode);
            m.strike(who, 0xddd, gun, 80.);
            m.maim(who, &[], &head, gun);
            assert!(m.is_dead(who));
            assert_eq!(m.wounds(who).lost(1), expected, "{mode:?}, arme {on_hit}");
            m.set_dismemberment(Dismemberment::Off);
            assert_eq!(m.wounds(who).lost(1), expected, "aucun effet rétroactif");
        }
    }

    #[test]
    #[ignore = "nécessite les données de Fallout New Vegas"]
    fn installed_sunnys_rifle_respects_the_mode_across_a_save() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let id = |key: &str| esm.forms_by_name[key];
        let (quest, rifle) = (id("vcg02"), id("weapnvvarmintrifle"));
        let first = id("vcg02gecko1ref");
        let second = id("vcg02gecko2ref");
        assert_eq!(esm.weapons[&rifle].on_hit, 3);
        let mut m = Machine::load(&esm);
        let parts = &esm.body_parts[&esm.resolved_actor(m.base_of(first)).unwrap().body_data];
        let head = parts.iter().find(|part| part.kind == 1).unwrap();
        m.set_actor_value(41, 100.);
        m.set_stage(quest, 25);
        let shoot = |m: &mut Machine, who| {
            for _ in 0..2 {
                let damage = m.hit(who, m.player_form(), rifle);
                m.wound(who, head, damage, rifle, m.player_form());
                m.maim(who, parts, head, rifle);
            }
            assert!(m.is_dead(who));
        };
        shoot(&mut m, first);
        for _ in 0..12 {
            m.desecrate(first, parts, head, rifle, 1.);
        }
        assert_eq!(m.wounds(first), Wounds::default());
        assert_eq!(m.quests()[&quest].stage, 45);
        let save = m.snapshot();
        let mut m = Machine::load(&esm);
        m.set_dismemberment(Dismemberment::AllWeapons);
        m.restore(save);
        shoot(&mut m, second);
        for _ in 0..12 {
            if m.wounds(second).has(1) { break; }
            m.desecrate(second, parts, head, rifle, 1.);
        }
        assert!(m.wounds(second).has(1));
        assert_eq!(m.wounds(first), Wounds::default());
        assert_eq!(m.quests()[&quest].stage, 50);
        assert!(m.quests()[&quest].objectives_completed.contains(&30));
    }
}
