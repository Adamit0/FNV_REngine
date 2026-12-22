//! La fiche du personnage : ce que le Pip-Boy affiche sous l'onglet « État ».
//!
//! Rien n'est écrit en dur ici de ce que le plugin publie. Les **noms** des caractéristiques
//! viennent des records `AVIF` — donc déjà traduits dans la langue de l'installation —, et les
//! **formules** des valeurs dérivées viennent des `GMST` : les points d'action valent
//! `fAVDActionPointsBase + Agilité × fAVDActionPointsMult`, la charge maximale
//! `fAVDCarryWeightsBase + Force × fAVDCarryWeightMult`, et ainsi de suite. Un mod qui rééquilibre
//! le jeu est donc suivi sans rien changer au moteur.
//!
//! Deux constantes seulement ne viennent pas des données, faute d'y figurer : le coefficient qui
//! relie une compétence à sa caractéristique, et le terme constant des points de vie. Toutes deux
//! vivent dans l'exécutable du jeu, et sont signalées comme telles.

use super::script::{Modifiers, actor_value_code};
use crate::formats::esm::EsmContents;

/// Les sept caractéristiques du S.P.E.C.I.A.L., dans l'ordre où le Pip-Boy les affiche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Strength,
    Perception,
    Endurance,
    Charisma,
    Intelligence,
    Agility,
    Luck,
}

pub const SPECIAL: [Special; 7] = [
    Special::Strength,
    Special::Perception,
    Special::Endurance,
    Special::Charisma,
    Special::Intelligence,
    Special::Agility,
    Special::Luck,
];

impl Special {
    /// Identifiant du record `AVIF` correspondant, qui porte le nom traduit.
    pub fn editor_id(self) -> &'static str {
        match self {
            Special::Strength => "AVStrength",
            Special::Perception => "AVPerception",
            Special::Endurance => "AVEndurance",
            Special::Charisma => "AVCharisma",
            Special::Intelligence => "AVIntelligence",
            Special::Agility => "AVAgility",
            Special::Luck => "AVLuck",
        }
    }

    /// Libellé de repli, si le plugin ne déclare pas la caractéristique.
    pub fn fallback_name(self) -> &'static str {
        match self {
            Special::Strength => "Force",
            Special::Perception => "Perception",
            Special::Endurance => "Endurance",
            Special::Charisma => "Charisme",
            Special::Intelligence => "Intelligence",
            Special::Agility => "Agilité",
            Special::Luck => "Chance",
        }
    }

    pub fn index(self) -> usize {
        SPECIAL.iter().position(|&s| s == self).unwrap_or(0)
    }
}

/// Une compétence, et la caractéristique qui la gouverne.
pub struct Skill {
    /// Identifiant du record `AVIF`.
    pub editor_id: &'static str,
    /// Nom de repli, si le plugin ne le déclare pas.
    pub fallback_name: &'static str,
    /// Nom du `GMST` qui donne sa valeur de base (`fAVDSkill<Nom>Base`).
    pub base_setting: &'static str,
    pub governed_by: Special,
}

/// Les treize compétences de New Vegas.
///
/// L'identifiant d'éditeur garde le nom hérité de Fallout 3 là où New Vegas a renommé la
/// compétence : `AVSmallGuns` est devenue « Armes à feu » et `AVThrowing` « Survie ». C'est le
/// `FULL` du record qui porte le nom actuel, pas l'identifiant.
pub const SKILLS: [Skill; 13] = [
    Skill { editor_id: "AVBarter", fallback_name: "Troc", base_setting: "fAVDSkillBarterBase", governed_by: Special::Charisma },
    Skill { editor_id: "AVEnergyWeapons", fallback_name: "Armes à énergie", base_setting: "fAVDSkillEnergyWeaponsBase", governed_by: Special::Perception },
    Skill { editor_id: "AVExplosives", fallback_name: "Explosifs", base_setting: "fAVDSkillExplosivesBase", governed_by: Special::Perception },
    Skill { editor_id: "AVSmallGuns", fallback_name: "Armes à feu", base_setting: "fAVDSkillSmallGunsBase", governed_by: Special::Agility },
    Skill { editor_id: "AVLockpick", fallback_name: "Crochetage", base_setting: "fAVDSkillLockpickBase", governed_by: Special::Perception },
    Skill { editor_id: "AVMedicine", fallback_name: "Médecine", base_setting: "fAVDSkillMedicineBase", governed_by: Special::Intelligence },
    Skill { editor_id: "AVMeleeWeapons", fallback_name: "Armes de corps à corps", base_setting: "fAVDSkillMeleeWeaponsBase", governed_by: Special::Strength },
    Skill { editor_id: "AVRepair", fallback_name: "Réparation", base_setting: "fAVDSkillRepairBase", governed_by: Special::Intelligence },
    Skill { editor_id: "AVScience", fallback_name: "Sciences", base_setting: "fAVDSkillScienceBase", governed_by: Special::Intelligence },
    Skill { editor_id: "AVSneak", fallback_name: "Discrétion", base_setting: "fAVDSkillSneakBase", governed_by: Special::Agility },
    Skill { editor_id: "AVSpeech", fallback_name: "Discours", base_setting: "fAVDSkillSpeechBase", governed_by: Special::Charisma },
    Skill { editor_id: "AVThrowing", fallback_name: "Survie", base_setting: "fAVDSkillSurvivalBase", governed_by: Special::Endurance },
    Skill { editor_id: "AVUnarmed", fallback_name: "Mains nues", base_setting: "fAVDSkillUnarmedBase", governed_by: Special::Endurance },
];

/// Valeur de départ de chaque caractéristique. Le jeu fait apparaître le personnage avec cinq
/// partout, puis laisse le joueur répartir cinq points de plus chez le docteur Mitchell.
const STARTING_SPECIAL: u8 = 5;

/// Combien une compétence gagne par point de sa caractéristique, et par point de Chance.
///
/// Ces deux coefficients sont les seuls de ce module que le plugin ne publie pas : ils sont câblés
/// dans l'exécutable du jeu, à côté de la base `fAVDSkill<Nom>Base` qui, elle, est un réglage.
const SKILL_PER_ATTRIBUTE: f32 = 2.0;
const SKILL_PER_LUCK: f32 = 0.5;

/// Terme constant des points de vie. Le plugin donne les deux autres termes de la somme
/// (`fAVDHealthEnduranceMult` et `fAVDHealthLevelMult`) mais pas celui-ci.
const BASE_HEALTH: f32 = 100.0;

/// Le S.P.E.C.I.A.L. et les compétences du moment, effets passagers compris.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Current {
    pub special: [u8; 7],
    pub skills: [u8; 13],
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Character {
    pub name: String,
    pub level: u32,
    /// Les sept caractéristiques, dans l'ordre de [`SPECIAL`].
    pub special: [u8; 7],
    /// Les treize compétences, dans l'ordre de [`SKILLS`].
    pub skills: [u8; 13],
    /// Ce que les niveaux et les livres ont ajouté à chaque compétence. Absent des parties d'avant
    /// la montée de niveau.
    #[serde(default)]
    pub spent: [i16; 13],
    /// Les points de vie et ce qui suit comptent les effets passagers, voir [`Character::derive`] ;
    /// le S.P.E.C.I.A.L. et les compétences ci-dessus, non.
    pub health: f32,
    pub max_health: f32,
    pub action_points: f32,
    pub carry_weight: f32,
    pub melee_damage: f32,
    /// Les compétences marquées chez Doc Mitchell, par rang dans [`SKILLS`]. Absent des
    /// sauvegardes d'avant les compétences marquées, d'où la valeur par défaut.
    #[serde(default)]
    pub tags: Vec<usize>,
    /// Les traits choisis chez Doc Mitchell, par FormID de `PERK`. Les aptitudes gagnées ensuite
    /// sont dans la machine à scripts, qui applique les unes et les autres.
    #[serde(default)]
    pub traits: Vec<u32>,
    /// Le visage choisi au Reflectron, ou `None` : celui du record du joueur.
    #[serde(default)]
    pub appearance: Option<super::reflectron::Appearance>,
}

impl Character {
    /// Le personnage tel qu'il commence une partie, calculé d'après les réglages du plugin.
    pub fn new(esm: &EsmContents) -> Self {
        Self::from_stats(esm, "Le Courrier".into(), 1, [STARTING_SPECIAL; 7])
    }

    pub fn from_stats(esm: &EsmContents, name: String, level: u32, special: [u8; 7]) -> Self {
        let luck = special[Special::Luck.index()] as f32;

        let skills = std::array::from_fn(|i| {
            let skill = &SKILLS[i];
            let attribute = special[skill.governed_by.index()] as f32;
            let base = esm.setting(skill.base_setting, 2.0);
            let value = base + SKILL_PER_ATTRIBUTE * attribute + (SKILL_PER_LUCK * luck).ceil();
            value.clamp(0.0, 100.0) as u8
        });

        let mut out = Self {
            name,
            level,
            special,
            skills,
            spent: [0; 13],
            health: 0.0,
            max_health: 0.0,
            action_points: 0.0,
            carry_weight: 0.0,
            melee_damage: 0.0,
            tags: Vec::new(),
            traits: Vec::new(),
            appearance: None,
        };
        out.derive(esm, &special, &Modifiers::default());
        out.health = out.max_health;
        out
    }

    fn points_for(esm: &EsmContents, agility: u8) -> f32 {
        esm.setting("fAVDActionPointsBase", 65.0) + f32::from(agility) * esm.setting("fAVDActionPointsMult", 3.0)
    }

    pub fn base_action_points(&self, esm: &EsmContents) -> f32 {
        Self::points_for(esm, self.special[Special::Agility.index()]).max(0.)
    }

    /// Recalcule les valeurs dérivées d'après un S.P.E.C.I.A.L. et ce que les effets en cours
    /// ajoutent.
    ///
    /// Les blessures restent : quand le maximum monte de 60 avec du Buffout, les points de vie aussi,
    /// et ils redescendent avec lui. Une fin d'effet ne tue pas, elle laisse au moins un point.
    fn derive(&mut self, esm: &EsmContents, special: &[u8; 7], modifiers: &Modifiers) {
        let value = |name: &str, default: f32| esm.setting(name, default);
        let attribute = |s: Special| special[s.index()] as f32;
        let max = BASE_HEALTH
            + value("fAVDHealthEnduranceOffset", 0.0)
            + attribute(Special::Endurance) * value("fAVDHealthEnduranceMult", 20.0)
            + self.level as f32 * value("fAVDHealthLevelMult", 5.0)
            + modifiers.get(16);
        let max = max.max(1.0);
        if max != self.max_health && self.health > 0.0 {
            self.health = (self.health + max - self.max_health).clamp(1.0, max);
        }
        self.max_health = max;
        self.action_points = (Self::points_for(esm, special[Special::Agility.index()]) + modifiers.get(12)).max(0.);
        self.carry_weight = value("fAVDCarryWeightsBase", 150.0)
            + attribute(Special::Strength) * value("fAVDCarryWeightMult", 10.0)
            + modifiers.get(13);
        self.melee_damage = value("fAVDMeleeDamageStrengthOffset", 0.0)
            + attribute(Special::Strength) * value("fAVDMeleeDamageStrengthMult", 0.5)
            + modifiers.get(17);
    }

    /// Applique les effets en cours : met à jour les valeurs dérivées, et rend le S.P.E.C.I.A.L. et
    /// les compétences du moment, ceux que le Pip-Boy montre et que les serrures testent.
    pub fn under(&mut self, esm: &EsmContents, modifiers: &Modifiers) -> Current {
        let special: [u8; 7] = std::array::from_fn(|i| {
            (f32::from(self.special[i]) + modifiers.get(5 + i as u32)).clamp(1.0, 10.0) as u8
        });
        let skills = std::array::from_fn(|i| {
            let skill = &SKILLS[i];
            let governed = |s: &[u8; 7]| {
                SKILL_PER_ATTRIBUTE * f32::from(s[skill.governed_by.index()])
                    + (SKILL_PER_LUCK * f32::from(s[Special::Luck.index()])).ceil()
            };
            let own = actor_value_code(skill.editor_id).map_or(0.0, |code| modifiers.get(code));
            (f32::from(self.skills[i]) + governed(&special) - governed(&self.special) + own).clamp(0.0, 100.0) as u8
        });
        self.derive(esm, &special, modifiers);
        Current { special, skills }
    }

    /// Un gain définitif sur une compétence : un niveau, un livre.
    pub fn raise_skill(&mut self, rank: usize, by: i32) {
        let before = i32::from(self.skills[rank]);
        let after = (before + by).clamp(0, 100);
        self.skills[rank] = after as u8;
        self.spent[rank] += (after - before) as i16;
    }

    /// Un gain définitif sur une caractéristique, et les compétences qui en dépendent.
    pub fn raise_special(&mut self, esm: &EsmContents, index: usize, by: i32) {
        let mut special = self.special;
        special[index] = (i32::from(special[index]) + by).clamp(1, 10) as u8;
        *self = self.rebuilt(esm, special, &self.tags);
    }

    /// Le même personnage refait sur d'autres caractéristiques et d'autres compétences
    /// marquées : ce que la création du personnage change, et tout ce qui en découle —
    /// compétences, points de vie, points d'action, charge.
    ///
    /// Une compétence marquée gagne `fAVDTagSkillBonus` (15 dans `FalloutNV.esm`).
    pub fn rebuilt(&self, esm: &EsmContents, special: [u8; 7], tags: &[usize]) -> Self {
        let mut out = Self::from_stats(esm, self.name.clone(), self.level, special);
        let bonus = esm.setting("fAVDTagSkillBonus", 15.0);
        for &tag in tags.iter().filter(|&&t| t < SKILLS.len()) {
            out.skills[tag] = (f32::from(out.skills[tag]) + bonus).min(100.0) as u8;
        }
        for (skill, &spent) in out.skills.iter_mut().zip(&self.spent) {
            *skill = (i16::from(*skill) + spent).clamp(0, 100) as u8;
        }
        out.spent = self.spent;
        if self.health < self.max_health {
            out.health = (out.max_health - (self.max_health - self.health)).max(1.0);
        }
        out.tags = tags.to_vec();
        out.traits = self.traits.clone();
        out.appearance = self.appearance.clone();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Marquer une compétence ajoute 15, et refaire le personnage suit ses nouvelles
    /// caractéristiques.
    #[test]
    fn rebuilding_applies_tags_and_new_special() {
        let hero = Character::new(&EsmContents::default());
        let sneak = SKILLS.iter().position(|s| s.editor_id == "AVSneak").unwrap();
        let tagged = hero.rebuilt(&EsmContents::default(), [5; 7], &[sneak]);
        assert_eq!(tagged.skills[sneak], hero.skills[sneak] + 15);
        let mut special = [5; 7];
        special[Special::Agility.index()] = 9;
        let agile = tagged.rebuilt(&EsmContents::default(), special, &tagged.tags);
        assert_eq!(agile.skills[sneak], tagged.skills[sneak] + 8, "deux points de compétence par point d'Agilité");
        assert!(agile.action_points > tagged.action_points);
        assert_eq!(agile.name, hero.name);
    }

    /// Le Buffout prête deux points de Force, trois d'Endurance et soixante points de vie. Les
    /// blessures ne bougent ni à la prise ni à la fin.
    #[test]
    fn passing_effects_never_reach_the_sheet() {
        let esm = EsmContents::default();
        let mut hero = Character::new(&esm);
        hero.health -= 50.0;
        let mut buffout = Modifiers::default();
        for (code, by) in [(5, 2.0), (7, 3.0), (16, 60.0)] {
            buffout.add(code, by);
        }
        let melee = SKILLS.iter().position(|s| s.editor_id == "AVMeleeWeapons").unwrap();
        let now = hero.under(&esm, &buffout);
        assert_eq!((now.special[0], now.special[2]), (7, 8));
        assert_eq!(now.skills[melee], hero.skills[melee] + 4);
        assert_eq!((hero.health, hero.max_health), (275.0, 325.0), "205 + 3 x 20 + 60, moins 50");
        assert_eq!(hero.special, [5; 7]);
        let after = hero.under(&esm, &Modifiers::default());
        assert_eq!(after, Current { special: hero.special, skills: hero.skills });
        assert_eq!((hero.health, hero.max_health), (155.0, 205.0));
    }

    /// Les points d'un niveau survivent à une fiche refaite, et une caractéristique relevée
    /// entraîne ses compétences.
    #[test]
    fn spent_points_survive_a_rebuild() {
        let esm = EsmContents::default();
        let mut hero = Character::new(&esm);
        hero.raise_skill(0, 12);
        hero.raise_skill(1, 200);
        assert_eq!((hero.skills[0], hero.skills[1], hero.spent[1]), (27, 100, 85));
        hero.raise_special(&esm, Special::Charisma.index(), 1);
        assert_eq!((hero.special[3], hero.skills[0]), (6, 29));
        assert_eq!(hero.rebuilt(&esm, [5; 7], &[]).skills[0], 27);
    }

    /// Sans plugin, les valeurs de repli sont celles de New Vegas : 80 points d'action et 200 de
    /// charge pour un personnage neuf.
    #[test]
    fn derives_the_starting_values_from_the_settings() {
        let hero = Character::new(&EsmContents::default());
        assert_eq!(hero.action_points, 80.0, "65 + 5 x 3");
        assert_eq!(hero.carry_weight, 200.0, "150 + 5 x 10");
        assert_eq!(hero.melee_damage, 2.5, "5 x 0,5");
        assert_eq!(hero.max_health, 205.0, "100 + 5 x 20 + 1 x 5");
        assert_eq!(hero.health, hero.max_health);
    }

    /// Une compétence vaut sa base, plus deux fois sa caractéristique, plus la moitié de la
    /// Chance arrondie au-dessus : 2 + 10 + 3 = 15 pour un personnage à cinq partout.
    #[test]
    fn a_skill_follows_its_governing_attribute() {
        let hero = Character::new(&EsmContents::default());
        assert!(hero.skills.iter().all(|&s| s == 15), "compétences : {:?}", hero.skills);
    }

    /// Les réglages du plugin priment : un mod qui double la base d'une compétence se voit.
    #[test]
    fn plugin_settings_override_the_defaults() {
        let mut esm = EsmContents::default();
        esm.settings.insert("favdskillbarterbase".to_string(), 22.0);
        esm.settings.insert("favdactionpointsbase".to_string(), 100.0);

        let hero = Character::new(&esm);
        assert_eq!(hero.skills[0], 35, "22 + 10 + 3");
        assert_eq!(hero.action_points, 115.0);
    }

    /// Chaque compétence connaît le `GMST` qui la décrit, et chaque caractéristique son `AVIF`.
    #[test]
    fn every_entry_names_its_record() {
        assert!(SKILLS.iter().all(|s| s.editor_id.starts_with("AV")));
        assert!(SKILLS.iter().all(|s| s.base_setting.starts_with("fAVDSkill")));
        assert!(SPECIAL.iter().all(|s| s.editor_id().starts_with("AV")));
        // Les sept caractéristiques sont distinctes et retrouvent leur rang.
        for (rank, &s) in SPECIAL.iter().enumerate() {
            assert_eq!(s.index(), rank);
        }
    }
}
