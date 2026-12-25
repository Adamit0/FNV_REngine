//! Les défis (`CHAL`) : tuer cinquante robots, vider dix poches, trouver tous les lieux du Grand Rien.

use std::collections::HashMap;

use super::{string_subrecord, subrecord, u16_at, u32_at, u32_subrecord};

/// Ce qu'un défi compte. Les numéros sont ceux du plugin ; ce que valent ses trois nombres se lit dans les
/// défis eux-mêmes, dont la description dit en clair ce qu'ils demandent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aim {
    /// Tuer, au choix : quelqu'un, quelqu'un d'une liste, avec une arme ou une compétence.
    Kill,
    /// Tuer dans une espèce : animaux, insectes, abominations, super mutants, goules, robots.
    Breed(u16),
    /// Toucher un membre. `feat` : 0 toucher, 1 d'un coup critique, 2 renverser, 3 estropier.
    Strike { limb: u16, feat: u16 },
    /// Découvrir un lieu.
    Find,
    /// Employer un objet.
    Use,
    /// Faire des dégâts, à un membre ou n'importe où.
    Damage { limb: u16 },
    /// Amasser des objets.
    Gather,
    /// Une des statistiques du joueur, par son numéro dans `sMiscStat…`.
    Tally(u16),
    /// C'est un script qui compte.
    Scripted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Challenge {
    pub form: u32,
    pub name: String,
    pub text: String,
    pub icon: String,
    pub aim: Aim,
    pub goal: f32,
    /// On annonce les progrès tous les tant.
    pub interval: f32,
    /// Il attend qu'un autre soit réussi (`UnlockChallenge`).
    pub locked: bool,
    /// Réussi, il recommence.
    pub recurring: bool,
    /// La compétence et le genre d'arme qu'il exige, ou zéro.
    pub skill: u16,
    pub weapon: u16,
    /// Les armes qu'il accepte, et sa cible : un objet, quelqu'un, un lieu, ou une liste.
    pub weapons: u32,
    pub target: u32,
    /// La récompense.
    pub script: u32,
}

const LOCKED: u32 = 1;
const RECURRING: u32 = 2;

#[derive(Debug, Clone, Default)]
pub struct Challenges {
    pub all: Vec<Challenge>,
    /// L'espèce de chaque créature, comme les défis la numérotent : un pour un animal, sept pour un robot.
    pub breeds: HashMap<u32, u16>,
}

impl Challenges {
    pub(super) fn read(&mut self, sig: &[u8], form: u32, body: &[u8]) {
        match sig {
            // Le genre d'une créature est numéroté à partir de zéro, et celui d'un défi à partir de un.
            b"CREA" => {
                if let Some(&breed) = subrecord(body, b"DATA").and_then(|data| data.first()) {
                    self.breeds.insert(form, u16::from(breed) + 1);
                }
            }
            b"CHAL" => {
                let Some(data) = subrecord(body, b"DATA").filter(|data| data.len() >= 24) else { return };
                let [kind, goal, flags, interval] = [0, 4, 8, 12].map(|at| u32_at(data, at));
                let [one, two, three] = [16, 18, 20].map(|at| u16_at(data, at));
                let aim = match kind {
                    0 | 1 => Aim::Kill,
                    2 => Aim::Breed(two),
                    3 => Aim::Strike { limb: one, feat: two },
                    4 => Aim::Find,
                    5 | 9 | 12 => Aim::Use,
                    8 => Aim::Damage { limb: one },
                    6 | 7 | 10 => Aim::Gather,
                    11 => Aim::Tally(one),
                    _ => Aim::Scripted,
                };
                let text = |sig: &[u8; 4]| string_subrecord(body, sig).unwrap_or_default();
                let link = |sig: &[u8; 4]| u32_subrecord(body, sig).unwrap_or(0);
                self.all.push(Challenge {
                    form,
                    name: text(b"FULL"),
                    text: text(b"DESC"),
                    icon: text(b"ICON"),
                    aim,
                    goal: goal.max(1) as f32,
                    interval: interval as f32,
                    locked: flags & LOCKED != 0,
                    recurring: flags & RECURRING != 0,
                    // Pour une espèce ou un membre, le deuxième nombre dit déjà autre chose.
                    skill: if matches!(aim, Aim::Kill | Aim::Damage { .. }) { two } else { 0 },
                    weapon: three,
                    weapons: link(b"XNAM"),
                    target: link(b"SNAM"),
                    script: link(b"SCRI"),
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn the_challenges_of_the_game_say_what_they_count() {
        let esm = super::super::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let find = |name: &str| {
            let form = esm.forms_by_name[name];
            esm.challenges.all.iter().find(|c| c.form == form).unwrap().clone()
        };
        assert!(esm.challenges.all.len() > 90);
        let robots = find("nvchallengedemisemachine");
        assert_eq!((robots.aim, robots.goal, robots.recurring), (Aim::Breed(7), 50.0, true));
        assert_eq!(find("nvchallengegoforeyes").aim, Aim::Damage { limb: 1 });
        assert_eq!(find("nvchallengerepair").aim, Aim::Tally(34));
        assert_eq!((find("nvchallengeupclose").skill, find("nvchallengekillone").weapon), (38, 4));
        assert!(find("nvchallengemurder").locked);
        // Chaque récompense est un script d'effet que le moteur a lu.
        assert!(esm.challenges.all.iter().all(|c| c.script == 0 || esm.scripts.contains_key(&c.script)));
        assert!(esm.challenges.breeds.values().all(|breed| (1..=8).contains(breed)));
    }
}
