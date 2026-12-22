//! Ce que coûte une attaque : des PA, et ce que le chargeur contient. Compter les coups de
//! détente comme App::fire, pas les projectiles. Rien n'est dépensé ici : c'est chaque tir qui paie.

use super::{EsmContents, Machine, Refusal, point};
use crate::formats::esm::Weapon;

/// Une arme automatique ne lâche pas une balle par attaque mais une rafale : une demi-seconde de tir,
/// faute de connaître la règle de l'exécutable. Un fusil d'assaut en tire quatre ou cinq.
const BURST: f32 = 0.5;

/// Les coups de détente d'une attaque.
pub fn rounds(weapon: &Weapon) -> u32 {
    if weapon.automatic { (weapon.shots_per_second * BURST).round().clamp(1., 20.) as u32 } else { 1 }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Budget {
    pub cost: f32,
    /// Les attaques que les PA permettent, puis celles que le chargeur permet.
    paid: u32,
    loaded: u32,
}

impl Budget {
    pub(super) fn for_weapon(data: &EsmContents, machine: &mut Machine, ap: f32) -> Option<Self> {
        let weapon = machine.player().weapon;
        let w = data.weapons.get(&weapon)?;
        let (key, fallback) = match w.anim_type {
            3 | 4 => ("fActionPointsAttackPistol", 20.),
            5..=7 => ("fActionPointsAttackRifle", 25.),
            8 => ("fActionPointsAttackHandle", 20.),
            9 => ("fActionPointsAttackLauncher", 40.),
            _ => return None,
        };
        let base = w.vats_cost.unwrap_or_else(|| data.setting(key, fallback));
        let cost = machine.through_perks(point::VATS_COST, base, weapon, 0);
        if !cost.is_finite() || cost <= 0. || !ap.is_finite() {
            return None;
        }
        let loaded = if w.ammo == 0 { u32::MAX } else { machine.player().clip / w.ammo_use.max(1) };
        // Un fond de chargeur vaut encore une rafale, écourtée.
        let loaded = loaded.div_ceil(rounds(w));
        let paid = ((ap.max(0.) + 0.01) / cost).floor() as u32;
        Some(Self { cost, paid, loaded })
    }

    /// Une attaque de plus après `queued` autres.
    pub(super) fn allows(&self, queued: usize) -> Result<(), Refusal> {
        if queued >= self.loaded as usize {
            Err(Refusal::NoAmmo)
        } else if queued >= self.paid as usize {
            Err(Refusal::LowPoints)
        } else {
            Ok(())
        }
    }

    pub(super) fn label(&self) -> String {
        let cost = format!("{:.1}", self.cost).trim_end_matches(".0").replace('.', ",");
        let text = match self.paid.min(self.loaded) {
            0 if self.loaded == 0 => "Munitions insuffisantes".into(),
            0 => "PA insuffisants".into(),
            1 => "1 tir".into(),
            n => format!("{n} tirs"),
        };
        format!("{cost} PA / tir   {text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_whole_shots_before_reloading_and_never_spend_anything() {
        let mut data = EsmContents::default();
        data.weapons.insert(1, Weapon { anim_type: 6, clip: 20, ammo: 2, ammo_use: 2, projectiles: 8, ..Default::default() });
        let mut m = Machine::load(&data);
        m.equip_weapon(1);
        let read = |m: &mut Machine, ap| Budget::for_weapon(&data, m, ap).unwrap();
        assert_eq!(read(&mut m, 80.).allows(0), Err(Refusal::NoAmmo));
        m.give(2, 5);
        assert_eq!(m.reload(), 5);
        assert_eq!(read(&mut m, 80.), Budget { cost: 25., paid: 3, loaded: 2 });
        assert_eq!(read(&mut m, 80.).allows(1), Ok(()));
        assert_eq!(read(&mut m, 80.).allows(2), Err(Refusal::NoAmmo));
        assert_eq!(read(&mut m, 25.).allows(1), Err(Refusal::LowPoints));
        assert_eq!(read(&mut m, 24.9).allows(0), Err(Refusal::LowPoints));
        assert_eq!(m.player().clip, 5);
        m.equip_weapon(0);
        assert!(Budget::for_weapon(&data, &mut m, 80.).is_none());
    }

    #[test]
    fn an_automatic_weapon_fires_a_burst_per_attack() {
        let mut data = EsmContents::default();
        let gun = Weapon { anim_type: 6, clip: 20, ammo: 2, ammo_use: 1, automatic: true, shots_per_second: 8., ..Default::default() };
        assert_eq!((rounds(&gun), rounds(&Weapon::default())), (4, 1));
        data.weapons.insert(1, gun);
        let mut m = Machine::load(&data);
        m.equip_weapon(1);
        m.give(2, 5);
        m.reload();
        assert_eq!(Budget::for_weapon(&data, &mut m, 500.).unwrap().loaded, 2, "quatre balles, puis la dernière");
    }

    #[test]
    #[ignore = "nécessite FalloutNV.esm"]
    fn installed_nine_mm_and_fast_shot_change_the_budget() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let mut m = Machine::load(&esm);
        let pistol = esm.forms_by_name["weapnv9mmpistol"];
        m.equip_weapon(pistol);
        m.give(esm.weapons[&pistol].ammo, 10);
        assert_eq!(m.reload(), 10);
        let read = |m: &mut Machine| Budget::for_weapon(&esm, m, 80.).unwrap();
        assert_eq!(read(&mut m).label(), "17 PA / tir   4 tirs");
        m.add_perk(0x135ec7);
        assert_eq!(read(&mut m).label(), "13,6 PA / tir   5 tirs");
        assert_eq!(m.player().clip, 10);
    }
}
