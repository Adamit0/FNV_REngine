//! Le projectile et les effets qu'une cartouche substitue à ceux de son arme.
use super::{EsmContents, Weapon, f32_at, subrecords, u32_at};
use std::collections::HashMap;

/// Opération sur une valeur de base. La soustraction est une addition signée.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Adjust {
    Keep,
    Add(f32),
    Scale(f32),
}

/// Profil à conserver pour tous les impacts d'une décharge, même après un changement d'arme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub projectile: u32,
    pub projectiles: u32,
    pub damage: Adjust,
    pub resistance: Adjust,
    pub threshold: Adjust,
    pub spread: Adjust,
    pub wear: Adjust,
    pub fatigue: Adjust,
}

#[derive(Default)]
struct Round {
    projectile: u32,
    count: u32,
    effects: Vec<u32>,
}

#[derive(Default)]
pub struct Ballistics {
    rounds: HashMap<u32, Round>,
    effects: HashMap<u32, (usize, Adjust)>,
}

impl Ballistics {
    pub(super) fn read(&mut self, sig: &[u8], id: u32, body: &[u8]) {
        if id == 0 || !matches!(sig, b"AMMO" | b"AMEF") { return; }
        let mut fields = subrecords(body);
        let mut data = None;
        let mut round = Round::default();
        for (sub, bytes) in &mut fields {
            match (sig, sub) {
                (b"AMMO", b"DAT2") | (b"AMEF", b"DATA") => {
                    if data.replace(bytes).is_some() { return; }
                }
                (b"AMMO", b"RCIL") => {
                    if bytes.len() != 4 || round.effects.len() == 6 { return; }
                    round.effects.push(u32_at(bytes, 0));
                }
                _ => {}
            }
        }
        if !fields.complete() { return; }
        if sig == b"AMMO" {
            if let Some(d) = data {
                // DAT2 est facultatif. On garde la plage de l'arme (DNAM +42, un octet).
                if !matches!(d.len(), 12 | 16 | 20) || u32_at(d, 0) > 255 { return; }
                round.count = u32_at(d, 0);
                round.projectile = u32_at(d, 4);
            }
            self.rounds.insert(id, round);
        } else if let Some(d) = data.filter(|d| d.len() == 12) {
            let value = f32_at(d, 8);
            if !value.is_finite() { return; }
            let adjust = match u32_at(d, 4) {
                0 => Adjust::Add(value),
                1 => Adjust::Scale(value),
                2 => Adjust::Add(-value),
                _ => return,
            };
            self.effects.insert(id, (u32_at(d, 0) as usize, adjust));
        }
    }
}

impl EsmContents {
    /// La machine choisit la cartouche compatible. Chacun des deux zéros de DAT2 garde
    /// la valeur de l'arme. Une référence non résolue ne doit pas produire un profil partiel.
    pub fn shot(&self, weapon: &Weapon, ammo: u32) -> Option<Shot> {
        let round = self.ballistics.rounds.get(&ammo)?;
        if round.projectile != 0 && !self.projectiles.contains_key(&round.projectile) { return None; }
        let mut effects = [Adjust::Keep; 6];
        for id in &round.effects {
            let &(kind, op) = self.ballistics.effects.get(id)?;
            let slot = effects.get_mut(kind)?;
            // Aucun cumul sur un même paramètre dans le jeu. Ne pas deviner l'ordre d'un mod.
            if *slot != Adjust::Keep { return None; }
            *slot = op;
        }
        let [damage, resistance, threshold, spread, wear, fatigue] = effects;
        Some(Shot {
            projectile: if round.projectile == 0 { weapon.projectile } else { round.projectile },
            projectiles: if round.count == 0 { weapon.projectiles.max(1) } else { round.count },
            damage, resistance, threshold, spread, wear, fatigue,
        })
    }
}
