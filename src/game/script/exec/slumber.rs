//! Ceux qui sont là sans y être : les inconscients, et ceux que la fatigue a mis à terre.
//!
//! Le jeu tient les deux à part, et ses scripts comptent dessus.
//!
//! - **`SetUnconscious`** coupe l'IA et rien d'autre : ni marche, ni parole, ni combat. Le corps ne
//!   tombe pas. C'est l'interrupteur des robots — 26 lignes de terminaux et 67 de scripts : les
//!   tourelles qu'on coupe, les Protectrons en veille d'HELIOS One, Victor quand il est débranché.
//! - **La fatigue sous zéro** met à terre, et l'on se relève quand elle remonte. Les hommes de main
//!   d'Orris font les morts ainsi : `setav fatigue -1` les couche, `setunconscious 1` les y laisse.
//!   Quand le joueur leur tire dessus, `setav fatigue 280` et `forceav fatigue -1` les font se
//!   relever, et leur script attend `GetKnockedState == 0` pour leur rendre leurs esprits.
//!
//! S'y ajoutent `Variable01` à `Variable10`, les cases que les scripts gardent sur quelqu'un :
//! `RobcoProtectronSCRIPT` y range si le robot est allumé, et 38 conditions de paquets les lisent.
use super::Machine;
use std::collections::{HashMap, HashSet};

/// Le numéro de la fatigue parmi les caractéristiques.
pub(super) const FATIGUE: u32 = 22;
/// Ceux de `Variable01` à `Variable10`.
pub(super) const VARIABLES: std::ops::RangeInclusive<u32> = 62..=71;
/// La fatigue de qui n'a rien subi : 3 622 des 3 811 personnages du jeu en ont 50 (`ACBS`+4).
const RESTED: f32 = 50.0;
/// Ce qu'on en regagne par seconde. Le plugin ne le dit pas : un coup de matraque (35 à 50) étourdit
/// ainsi quelques secondes, et le gaz soporifique (300) une demi-minute.
const RECOVERY: f32 = 10.0;

/// La fatigue de quelqu'un : `setav` règle celle où il revient, le reste n'en change que le moment.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Fatigue {
    base: f32,
    now: f32,
}

/// Dans quel état est quelqu'un qui ne fait plus rien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limp {
    /// Inconscient : figé là où il est.
    Still,
    /// À terre.
    Down,
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Slumber {
    unconscious: HashSet<u32>,
    fatigue: HashMap<u32, Fatigue>,
    variables: HashMap<u32, HashMap<u32, f32>>,
}

/// Une valeur que les scripts changent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Change {
    /// `SetAV` : la valeur de base.
    Set(f32),
    /// `ForceAV` : la valeur du moment.
    Force(f32),
    /// `ModAV`.
    Add(f32),
    /// `DamageAV`, `RestoreAV` : jamais au-delà de la base.
    Heal(f32),
}

impl Slumber {
    /// Le temps repose.
    pub(super) fn rest(&mut self, dt: f32) {
        self.fatigue.retain(|_, f| {
            f.now = (f.now + RECOVERY * dt).min(f.base.max(f.now));
            f.now != RESTED || f.base != RESTED
        });
    }
}

impl Machine {
    pub fn is_unconscious(&self, form: u32) -> bool {
        self.slumber.unconscious.contains(&form)
    }

    /// `SetUnconscious`. Un mort n'a plus rien à perdre, et le joueur garde ses commandes.
    pub fn set_unconscious(&mut self, form: u32, on: bool) {
        if form == 0 || form == self.player_form || self.facts_of(form).is_none() {
            return;
        }
        let changed = match on {
            true => !self.is_dead(form) && self.slumber.unconscious.insert(form),
            false => self.slumber.unconscious.remove(&form),
        };
        if changed {
            println!("[Script] {form:08X} {}.", if on { "perd conscience" } else { "reprend conscience" });
            if on {
                self.stop_combat(form);
            }
        }
    }

    /// La commande `assommer` de la console : à terre, comme sous des coups de matraque.
    pub fn knock_out(&mut self, form: u32) {
        if !self.is_dead(form) && self.facts_of(form).is_some() {
            self.change_own(form, FATIGUE, Change::Heal(-RESTED * 2.0));
        }
    }

    /// À terre, la fatigue l'ayant emporté : ce que dit `GetKnockedState`.
    pub fn is_down(&self, form: u32) -> bool {
        self.slumber.fatigue.get(&form).is_some_and(|f| f.now < 0.0)
    }

    pub fn limp(&self, form: u32) -> Option<Limp> {
        match (self.is_down(form), self.is_unconscious(form)) {
            (true, _) => Some(Limp::Down),
            (false, true) => Some(Limp::Still),
            _ => None,
        }
    }

    /// Il est là, vivant et maître de lui : il peut voir, parler, marcher et se battre.
    pub fn can_act(&self, form: u32) -> bool {
        self.can_target(form) && self.limp(form).is_none()
    }

    /// Ce que les scripts ont écrit sur un habitant, pour les valeurs que le moteur tient.
    pub(super) fn own_value(&self, form: u32, code: u32, base: bool) -> Option<f32> {
        if code == FATIGUE {
            return Some(self.slumber.fatigue.get(&form).map_or(RESTED, |f| if base { f.base } else { f.now }));
        }
        VARIABLES
            .contains(&code)
            .then(|| self.slumber.variables.get(&form).and_then(|held| held.get(&code)).copied().unwrap_or(0.0))
    }

    pub(super) fn change_own(&mut self, form: u32, code: u32, change: Change) {
        if code == FATIGUE {
            let f = self.slumber.fatigue.entry(form).or_insert(Fatigue { base: RESTED, now: RESTED });
            match change {
                // Une base qui baisse emporte la valeur du moment ; qui monte, elle la laisse remonter.
                Change::Set(value) => *f = Fatigue { base: value, now: if f.now < 0.0 { f.now.min(value) } else { value } },
                Change::Force(value) => f.now = value,
                Change::Add(by) => *f = Fatigue { base: f.base + by, now: f.now + by },
                Change::Heal(by) => f.now = (f.now + by).min(f.base.max(f.now)),
            }
            if self.is_down(form) {
                self.stop_combat(form);
            }
        } else if VARIABLES.contains(&code) {
            let held = self.slumber.variables.entry(form).or_default().entry(code).or_insert(0.0);
            *held = match change {
                Change::Set(value) | Change::Force(value) => value,
                Change::Add(by) | Change::Heal(by) => *held + by,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Event, Frame};
    use super::*;
    use crate::formats::esm::{Actor, ActorStats, EsmContents, Script, ScriptKind};

    const ROBOT: u32 = 0x101;
    const OTHER: u32 = 0x102;

    fn machine(source: &str) -> Machine {
        let mut esm = EsmContents::default();
        let stats = Some(ActorStats { base_health: 50, endurance: 1, level: 1, ..Default::default() });
        for (reference, base) in [(ROBOT, 0x201), (OTHER, 0x202)] {
            esm.bases.insert(reference, base);
            esm.actors.insert(base, Actor { stats, ..Default::default() });
        }
        esm.object_scripts.insert(0x201, 0x900);
        let kind = ScriptKind::Object;
        esm.scripts.insert(
            0x900,
            Script { editor_id: "Essai".into(), kind, source: source.into(), variables: vec![], indices: vec![] },
        );
        ready(Machine::load(&esm))
    }

    /// Une image a déjà tourné : les scripts ont leur budget.
    fn ready(mut m: Machine) -> Machine {
        m.budget = m.ceiling;
        m
    }

    /// `RobcoProtectronSCRIPT` : éteint tant que sa case vaut 0, on l'allume et on l'éteint.
    #[test]
    fn a_robot_is_switched_by_the_box_its_script_keeps() {
        let mut m = machine(
            "scn Essai\nbegin OnLoad\nif getav variable01 == 0\nsetUnconscious 1\nendif\nend\n\
             begin OnActivate\nif GetUnconscious == 1\nsetav variable01 1\nsetUnconscious 0\nelse\n\
             setav variable01 0\nsetUnconscious 1\nendif\nend\n",
        );
        let player = m.player_form();
        assert!(m.can_act(ROBOT));
        m.fire_matching(ROBOT, Event::OnLoad, 0, 0);
        assert_eq!(m.limp(ROBOT), Some(Limp::Still));
        assert!(m.can_target(ROBOT) && !m.can_act(ROBOT), "on peut encore le viser");
        // Éteint, il n'attaque personne, même si on le frappe.
        m.start_combat(ROBOT, OTHER);
        m.strike(ROBOT, OTHER, 0, 5.0);
        assert_eq!(m.combat_target(ROBOT), None);

        m.fire_matching(ROBOT, Event::OnActivate, player, player);
        assert_eq!((m.limp(ROBOT), m.own_value(ROBOT, 62, false)), (None, Some(1.0)));
        m.start_combat(ROBOT, OTHER);
        assert_eq!(m.combat_target(ROBOT), Some(OTHER));
        // Le couper l'arrête en plein combat, et la partie enregistrée s'en souvient.
        m.fire_matching(ROBOT, Event::OnActivate, player, player);
        assert_eq!(m.combat_target(ROBOT), None);
        let saved = serde_json::to_string(&m.snapshot()).unwrap();
        m.set_unconscious(ROBOT, false);
        m.restore(serde_json::from_str(&saved).unwrap());
        assert_eq!(m.limp(ROBOT), Some(Limp::Still));
    }

    /// Les hommes d'Orris : à terre pour de bon, puis relevés par le même calcul que leur script.
    #[test]
    fn fatigue_below_zero_puts_one_down_until_it_comes_back() {
        let mut m = machine("scn Essai\n");
        let wait = |m: &mut Machine, seconds: f32| {
            m.tick(Frame { delta: seconds, ..Default::default() });
        };
        m.change_own(OTHER, FATIGUE, Change::Set(-1.0));
        m.set_unconscious(OTHER, true);
        wait(&mut m, 600.0);
        assert_eq!(m.limp(OTHER), Some(Limp::Down), "une base négative ne remonte jamais");

        m.change_own(OTHER, FATIGUE, Change::Force(-310.0));
        m.change_own(OTHER, FATIGUE, Change::Set(280.0));
        assert!(m.is_down(OTHER), "la base ne relève pas d'un coup");
        m.change_own(OTHER, FATIGUE, Change::Force(-1.0));
        wait(&mut m, 0.05);
        assert!(m.is_down(OTHER));
        wait(&mut m, 0.5);
        // Debout, mais son script ne lui a pas encore rendu ses esprits.
        assert_eq!((m.is_down(OTHER), m.limp(OTHER)), (false, Some(Limp::Still)));
        m.set_unconscious(OTHER, false);
        assert!(m.can_act(OTHER));

        // Une matraque : quelques secondes, et une vieille fatigue ne laisse pas de trace.
        m.knock_out(ROBOT);
        wait(&mut m, 4.0);
        assert!(m.is_down(ROBOT));
        wait(&mut m, 30.0);
        assert!(m.can_act(ROBOT) && !m.slumber.fatigue.contains_key(&ROBOT));
    }

    #[test]
    fn neither_the_dead_nor_the_player_lose_consciousness() {
        let mut m = machine("scn Essai\n");
        m.sync_health(1, 100.0, 100.0);
        let player = m.player_form();
        m.set_unconscious(player, true);
        m.slay(OTHER);
        m.set_unconscious(OTHER, true);
        assert!(m.limp(player).is_none() && m.limp(OTHER).is_none());
    }

    /// Le vrai jeu : Fisto s'éteint à son chargement, et les hommes d'Orris tombent sous ses balles
    /// puis se relèvent sous celles du joueur.
    #[test]
    #[ignore = "nécessite FalloutNV.esm"]
    fn installed_fisto_sleeps_and_the_thugs_of_orris_get_up() {
        let path = crate::vfs::installed_data();
        let esm = crate::formats::esm::load(&path.join("FalloutNV.esm")).unwrap();
        let id = |key: &str| esm.forms_by_name[key];
        let mut m = ready(Machine::load(&esm));
        let player = m.player_form();
        let fisto = id("vfsfistoref");
        m.fire_matching(fisto, Event::OnLoad, 0, 0);
        assert_eq!(m.limp(fisto), Some(Limp::Still));
        let pose = m.limp_idle(&esm.gestures, fisto, r"meshes\Creatures\Protectron");
        assert_eq!(pose, Some(r"meshes\Creatures\Protectron\IdleAnims\MTSpecialIdle_Deactivate.kf"));
        assert_eq!(m.limp_idle(&esm.gestures, id("vfsorristhug01ref"), crate::game::animator::ACTIONS), None);

        let thugs: Vec<u32> = (1..=4).map(|n| id(&format!("vfsorristhug0{n}ref"))).collect();
        for &thug in &thugs[..3] {
            m.strike(thug, id("vfsorrisref"), 0, 1.0);
            assert_eq!(m.limp(thug), Some(Limp::Down));
        }
        m.strike(thugs[0], player, 0, 1.0);
        m.tick(Frame { delta: 1.0, ..Default::default() });
        assert!(thugs[..3].iter().all(|&thug| !m.is_down(thug) && m.is_unconscious(thug)));
    }
}
