//! L'usure des choses qui se détruisent : voir [`esm::wreck`].

use super::*;
use crate::formats::esm::wreck::{BROKEN, CAPPED, VANISHES};

/// Où en est une chose abîmée.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Wear {
    lost: f32,
    /// Combien de paliers elle a franchis.
    passed: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Wrecks {
    wear: HashMap<u32, Wear>,
    /// Ce que son épave remplace : la référence demeure pour les scripts, on ne la voit plus.
    masked: HashSet<u32>,
}

impl Machine {
    /// Son épave a-t-elle pris sa place ?
    pub(super) fn is_masked(&self, form: u32) -> bool {
        self.wrecks.masked.contains(&form)
    }

    /// Le palier où elle en est, tel que les scripts le comptent.
    pub(super) fn destruction_stage(&self, form: u32) -> f32 {
        let tiers = self.wreck_sites.get(&form).and_then(|site| self.wreck_kinds.get(&site.base)).map(|kind| &kind.tiers);
        match (tiers, self.wrecks.wear.get(&form)) {
            (Some(tiers), Some(wear)) if wear.passed > 0 => f32::from(tiers[wear.passed.min(tiers.len()) - 1].number),
            _ => f32::from(u8::from(self.is_destroyed(form))),
        }
    }

    /// Les dégâts d'une arme contre une chose.
    pub fn batter(&mut self, form: u32, weapon: u32) -> bool {
        let damage = self.combat.damage.get(&weapon).copied().unwrap_or_default().base;
        self.damage_object(form, damage.max(1.0))
    }

    /// Reste-t-il de quoi la détruire ? Son épave compte : une voiture en feu peut encore sauter.
    pub fn can_break(&self, form: u32) -> bool {
        let left = self.wreck_sites.get(&form).and_then(|site| self.wreck_kinds.get(&site.base)).map_or(0, |kind| kind.tiers.len());
        let passed = self.wrecks.wear.get(&form).map_or(0, |wear| wear.passed);
        passed < left && self.is_enabled(form) && !self.objects.get(&form).is_some_and(|o| o.deleted)
    }

    /// Abîme une chose. Rend `false` si elle ne craint rien, ou n'a plus rien à perdre.
    pub fn damage_object(&mut self, form: u32, by: f32) -> bool {
        let (sites, kinds) = (self.wreck_sites.clone(), self.wreck_kinds.clone());
        let Some(site) = sites.get(&form) else { return false };
        let kind = &kinds[&site.base];
        let mut wear = self.wrecks.wear.get(&form).copied().unwrap_or_default();
        if by.is_nan() || by <= 0.0 || !self.can_break(form) {
            return false;
        }
        wear.lost += by;
        let from = wear.passed;
        while let Some(tier) = kind.tiers.get(wear.passed) {
            if (1.0 - wear.lost / kind.health) * 100.0 > tier.below {
                break;
            }
            wear.passed += 1;
            if tier.flags & CAPPED != 0 {
                wear.lost = wear.lost.min(kind.health * (1.0 - tier.below / 100.0));
                break;
            }
        }
        self.wrecks.wear.insert(form, wear);
        for rank in from..wear.passed {
            let tier = &kind.tiers[rank];
            println!("[Destruction] {form:08X} passe au palier {}.", tier.number);
            if tier.explosion != 0 {
                let at = esm::Standing { place: site.place, position: site.heart(kind), yaw: 0.0 };
                self.effects.push(Effect::Blast { base: tier.explosion, at });
            }
            if tier.flags & BROKEN != 0 {
                self.break_down(form);
            }
            if let Some(&(_, hulk)) = site.hulks.iter().find(|(of, _)| *of == rank) {
                for &(_, other) in site.hulks.iter().filter(|(of, _)| *of < rank) {
                    self.show(other, false);
                }
                self.wrecks.masked.insert(form);
                self.effects.push(Effect::Shown { form, visible: false });
                self.show(hulk, true);
            }
            self.budget = self.budget.max(1);
            self.run_event(form, &Event::OnDestructionStageChange);
            if tier.flags & VANISHES != 0 {
                self.show(form, false);
            }
        }
        true
    }

    /// Ce qui a pris feu achève de brûler.
    pub(super) fn tick_wrecks(&mut self, dt: f32) {
        if self.wrecks.wear.is_empty() || dt <= 0.0 {
            return;
        }
        let burning: Vec<(u32, f32)> = self.wrecks.wear.iter().filter_map(|(&form, wear)| {
            let kind = self.wreck_kinds.get(&self.wreck_sites.get(&form)?.base)?;
            let burn = kind.tiers.get(wear.passed.checked_sub(1)?)?.burn;
            (burn > 0.0 && wear.passed < kind.tiers.len()).then_some((form, burn))
        }).collect();
        for (form, burn) in burning {
            self.damage_object(form, burn * dt);
        }
    }
}

impl Machine {
    /// Ce qui a été détruit dans ce lieu redevient entier.
    pub(super) fn mend_wrecks(&mut self, holds: impl Fn(&esm::wreck::Site) -> bool) {
        let sites = self.wreck_sites.clone();
        let worn: Vec<u32> = self.wrecks.wear.keys().copied().filter(|form| sites.get(form).is_some_and(&holds)).collect();
        for form in worn {
            self.mend_one(form);
        }
    }

    /// Une seule chose redevient entière : `ClearDestruction`.
    pub(super) fn mend_one(&mut self, form: u32) {
        let (sites, kinds) = (self.wreck_sites.clone(), self.wreck_kinds.clone());
        self.repair_thing(form);
        if sites.contains_key(&form) {
            let (site, passed) = (&sites[&form], self.wrecks.wear.remove(&form).map_or(0, |wear| wear.passed));
            let tiers = &kinds[&site.base].tiers[..passed];
            for &(_, hulk) in &site.hulks {
                self.show(hulk, false);
            }
            if tiers.iter().any(|tier| tier.flags & VANISHES != 0) {
                self.show(form, true);
            }
            if self.wrecks.masked.remove(&form) && self.is_enabled(form) {
                self.effects.push(Effect::Shown { form, visible: true });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::wreck::{Site, Tier, Wreck};

    const TRAP: u32 = 0x100;
    const HULK: u32 = 0xFF00_0001;

    fn machine() -> Machine {
        let tier = |below, number, flags, burn, explosion| Tier { below, number, flags, burn, explosion, model: String::new() };
        let trap = Wreck { health: 10.0, tiers: vec![tier(100.0, 0, 0, 0.0, 0), tier(99.0, 1, 5, 50.0, 0), tier(0.0, 2, VANISHES, 0.0, 9)], ..Wreck::default() };
        let site = Site { place: 0, base: 0x50, position: [0.0; 3], rotation: [0.0; 3], scale: 1.0, hulks: vec![(1, HULK)] };
        let mut esm = EsmContents { wrecks: Arc::new([(0x50, trap)].into()), wreck_sites: Arc::new([(TRAP, site)].into()), ..Default::default() };
        let stage = Arc::make_mut(&mut esm.stage);
        stage.add_dormant([HULK].into_iter());
        stage.add_movable([TRAP].into_iter());
        esm.bases.extend([(TRAP, 0x50), (HULK, 0x51)]);
        Machine::load(&esm)
    }

    #[test]
    fn a_gas_trap_catches_fire_then_blows_up() {
        let mut m = machine();
        assert_eq!(m.destruction_stage(TRAP), 0.0);
        assert!(m.damage_object(TRAP, 500.0));
        assert_eq!(m.destruction_stage(TRAP), 1.0, "les dégâts s'arrêtent au palier");
        assert!(m.is_destroyed(TRAP) && !m.is_present(TRAP) && m.is_enabled(TRAP) && m.is_enabled(HULK), "l'épave a pris sa place");
        m.effects.clear();
        for _ in 0..3 {
            m.tick_wrecks(0.1);
        }
        assert_eq!(m.destruction_stage(TRAP), 2.0);
        assert!(m.effects.iter().any(|e| matches!(e, Effect::Blast { base: 9, .. })));
        assert!(!m.is_enabled(TRAP) && !m.damage_object(TRAP, 5.0));

        // Le lieu se refait : il est de nouveau entier, et peut sauter encore.
        m.mend_wrecks(|site| site.place == 7);
        assert!(!m.is_present(TRAP), "ce n'est pas son lieu");
        m.mend_wrecks(|site| site.place == 0);
        assert!(m.is_present(TRAP) && !m.is_enabled(HULK) && !m.is_destroyed(TRAP) && m.destruction_stage(TRAP) == 0.0);
        assert!(m.damage_object(TRAP, 5.0));
    }

    #[test]
    fn what_has_no_health_is_never_hurt() {
        assert!(!machine().damage_object(0x999, 50.0));
    }
}
