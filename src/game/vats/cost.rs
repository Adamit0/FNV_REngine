//! Prévision avant rechargement. Compter les coups de détente comme App::fire,
//! pas les projectiles. Aucune munition ni aucun PA ne sont réservés ici.

use super::{EsmContents, Machine, point};

#[derive(Debug, PartialEq)]
pub(super) struct Budget {
    cost: f32,
    shots: u32,
    empty: bool,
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
        let shots = ((ap.max(0.) / cost).floor() as u32).min(loaded);
        Some(Self { cost, shots, empty: loaded == 0 })
    }

    pub(super) fn label(&self) -> String {
        let cost = format!("{:.1}", self.cost).trim_end_matches(".0").replace('.', ",");
        let text = match self.shots {
            0 if self.empty => "Munitions insuffisantes".into(),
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
    use crate::formats::esm::Weapon;

    #[test]
    fn count_whole_shots_before_reloading_and_never_spend_anything() {
        let mut data = EsmContents::default();
        data.weapons.insert(1, Weapon { anim_type: 6, clip: 20, ammo: 2, ammo_use: 2, projectiles: 8, ..Default::default() });
        let mut m = Machine::load(&data);
        m.equip_weapon(1);
        let read = |m: &mut Machine, ap| Budget::for_weapon(&data, m, ap).unwrap();
        assert!(read(&mut m, 80.).empty);
        m.give(2, 5);
        assert_eq!(m.reload(), 5);
        assert_eq!(read(&mut m, 80.), Budget { cost: 25., shots: 2, empty: false });
        assert_eq!(read(&mut m, 25.).shots, 1);
        assert_eq!(read(&mut m, 24.9).shots, 0);
        assert_eq!(m.player().clip, 5);
        m.equip_weapon(0);
        assert!(Budget::for_weapon(&data, &mut m, 80.).is_none());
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
