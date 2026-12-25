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

    /// Arrache un membre sans rien demander à personne : la console.
    pub fn tear(&mut self, who: u32, parts: &[Part], kind: u8, burst: bool) -> bool {
        let known = parts.iter().any(|p| p.kind == kind) && kind <= 13;
        if known && who != self.player_form && self.is_dead(who) {
            let mut wounds = self.wounds(who);
            wounds.lose(kind, burst);
            if kind == 0 {
                parts.iter().filter(|p| p.kind <= 13 && p.gore.severable).for_each(|p| wounds.lose(p.kind, false));
            }
            self.ledger.maimed.insert(who, wounds);
        }
        known
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::vats::HUMANOID;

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
}
