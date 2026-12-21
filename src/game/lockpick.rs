//! Crocheter une serrure : la mécanique, et l'encart d'origine (`lockpick_menu.xml`).
//!
//! Le jeu montre deux modèles, et leurs séquences disent toute la règle. `LockInterface01.NIF` a
//! `Forward`, où la serrure et le tournevis arrivent (1,33 s), et `Backward`, où le barillet fait
//! son quart de tour ; `BobbyPin01.NIF` a `Forward`, `Backward`, où l'épingle suit le barillet, et
//! `Left`, où elle casse. Le joueur incline l'épingle, force sur le tournevis, et le barillet
//! tourne d'autant plus loin que l'épingle est près du bon angle.
//!
//! Les réglages de ce mini-jeu (`fSweetSpot…`, `fPickBreakSecs`…) sont câblés dans l'exécutable et
//! absents du plugin : les valeurs d'ici sont les nôtres, choisies pour qu'une serrure facile cède
//! en une ou deux épingles et qu'une très difficile en coûte plusieurs.

use super::tile::{Placement, SystemColors, TileId, Tiles};
use crate::formats::esm::{EsmContents, Lock};
use crate::render::ui::{DrawList, Rect};

/// Inclinaison maximale de l'épingle, de part et d'autre, en degrés.
pub const REACH: f32 = 90.0;
/// Demi-largeur de la zone où tout s'ouvre, par difficulté, en degrés.
const SWEET: [f32; 5] = [14.0, 11.0, 8.0, 5.5, 3.5];
/// Au-delà de cette zone, sur combien de degrés le barillet refuse de plus en plus tôt.
const FALLOFF: f32 = 55.0;
/// Durée d'un quart de tour complet, en secondes.
const TURN: f32 = 0.9;
/// Temps qu'une épingle résiste quand on force contre l'arrêt.
const ENDURANCE: f32 = 0.7;
/// Durée des séquences d'arrivée de la serrure et de l'épingle.
pub const ENTER: f32 = 1.34;
pub const PIN_ENTER: f32 = 1.0;
/// Durée de `Left`, l'épingle cassée qui tombe.
pub const SNAP: f32 = 0.47;
/// Le temps de voir la serrure ouverte avant que l'écran se referme.
const SAVOUR: f32 = 0.5;
/// Un cliquetis tous les tant de degrés d'épingle.
const CLICK: f32 = 9.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    /// La serrure se présente.
    Entering(f32),
    Working,
    /// L'épingle vient de casser ; une autre prend sa place.
    Broken(f32),
    Open(f32),
}

/// Ce qui vient de se produire, et qu'il faut faire entendre ou appliquer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    PinMoved,
    Turning,
    /// Le barillet bute : l'épingle souffre.
    Stopped,
    PinBroke,
    Unlocked,
    /// L'écran peut se refermer : la serrure est ouverte.
    Finished,
}

pub struct Lockpick {
    pub form: u32,
    pub lock: Lock,
    pub skill: u8,
    /// L'angle qui ouvre.
    sweet: f32,
    /// L'angle de l'épingle, et la part du quart de tour déjà faite.
    pub pin: f32,
    pub turn: f32,
    health: f32,
    pub phase: Phase,
    forcing: bool,
    stopped: bool,
    moved: f32,
}

impl Lockpick {
    /// `chance` place la bonne inclinaison : 0 tout à gauche, 1 tout à droite.
    pub fn new(form: u32, lock: Lock, skill: u8, chance: f32) -> Self {
        Self {
            form,
            lock,
            skill,
            sweet: (chance.clamp(0.0, 1.0) * 2.0 - 1.0) * (REACH - 5.0),
            pin: 0.0,
            turn: 0.0,
            health: 1.0,
            phase: Phase::Entering(0.0),
            forcing: false,
            stopped: false,
            moved: 0.0,
        }
    }

    /// Ce que le joueur a de mieux que le strict nécessaire, de 0 à 1.
    fn margin(&self) -> f32 {
        f32::from(self.skill.saturating_sub(self.lock.level)) / 100.0
    }

    /// Jusqu'où le barillet accepte de tourner pour l'inclinaison actuelle ; 1 l'ouvre.
    fn limit(&self) -> f32 {
        let sweet = SWEET[self.lock.rank().min(4)] * (1.0 + self.margin());
        let off = (self.pin - self.sweet).abs() - sweet;
        if off <= 0.0 { 1.0 } else { (0.9 * (1.0 - off / FALLOFF)).max(0.04) }
    }

    /// Incline l'épingle. Le barillet engagé la retient.
    pub fn lean(&mut self, angle: f32) -> Option<Event> {
        if self.phase != Phase::Working || self.turn > 0.02 {
            return None;
        }
        let angle = angle.clamp(-REACH, REACH);
        self.moved += (angle - self.pin).abs();
        self.pin = angle;
        (self.moved >= CLICK).then(|| {
            self.moved = 0.0;
            Event::PinMoved
        })
    }

    /// Une image : `forcing` tant que le joueur pèse sur le tournevis.
    pub fn advance(&mut self, dt: f32, forcing: bool) -> Option<Event> {
        match &mut self.phase {
            Phase::Entering(t) => {
                *t += dt;
                if *t >= ENTER {
                    self.phase = Phase::Working;
                }
                None
            }
            Phase::Broken(t) => {
                *t += dt;
                self.turn = (self.turn - dt / TURN * 2.0).max(0.0);
                if *t >= SNAP + PIN_ENTER {
                    self.phase = Phase::Working;
                    self.turn = 0.0;
                }
                None
            }
            Phase::Open(t) => {
                *t += dt;
                (*t >= SAVOUR).then_some(Event::Finished)
            }
            Phase::Working if !forcing => {
                self.forcing = false;
                self.stopped = false;
                self.turn = (self.turn - dt / TURN * 1.5).max(0.0);
                None
            }
            Phase::Working => {
                let started = !std::mem::replace(&mut self.forcing, true);
                let limit = self.limit();
                self.turn = (self.turn + dt / TURN).min(limit);
                if self.turn >= 1.0 {
                    self.phase = Phase::Open(0.0);
                    return Some(Event::Unlocked);
                }
                if self.turn >= limit {
                    self.health -= dt / (ENDURANCE * (1.0 + self.margin()));
                    if self.health <= 0.0 {
                        self.health = 1.0;
                        self.forcing = false;
                        self.stopped = false;
                        self.phase = Phase::Broken(0.0);
                        return Some(Event::PinBroke);
                    }
                    if !std::mem::replace(&mut self.stopped, true) {
                        return Some(Event::Stopped);
                    }
                }
                started.then_some(Event::Turning)
            }
        }
    }

    /// De combien l'épingle tremble, de 0 à 1 : elle prévient avant de casser.
    pub fn strain(&self) -> f32 {
        if self.stopped { 1.0 - self.health } else { 0.0 }
    }

    /// Les chances sur cent de forcer la serrure d'un coup. Rater la coince pour de bon.
    pub fn force_chance(&self) -> u8 {
        (i32::from(self.skill) - i32::from(self.lock.level) + 25).clamp(5, 95) as u8
    }

    /// Tente le coup, `roll` tiré de 0 à 100.
    pub fn force(&mut self, roll: f32) -> bool {
        let held = roll < f32::from(self.force_chance());
        if held {
            self.phase = Phase::Open(0.0);
        }
        held
    }
}

/// Ce que l'encart écrit.
pub struct View {
    pub skill: u8,
    pub pins: i32,
    pub level: String,
    pub chance: u8,
    pub status: Option<String>,
}

/// Les boutons de l'encart, pour la souris.
pub const FORCE: usize = 0;
pub const EXIT: usize = 1;

pub struct Panel {
    root: TileId,
    values: [TileId; 3],
    buttons: [TileId; 2],
    status: Option<TileId>,
}

impl Panel {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let root = tiles.load_menu("lockpick_menu.xml")?;
        let find = |name: &str| tiles.find(root, name);
        Some(Self {
            values: [find("lpm_skilldisplay")?, find("lpm_pickcountdisplay")?, find("lpm_leveldisplay")?],
            buttons: [find("lpm_forcelockbutton")?, find("lpm_exitbutton")?],
            status: find("lpm_statustext"),
            root,
        })
    }

    pub fn draw(
        &self,
        tiles: &mut Tiles,
        list: &mut DrawList,
        colors: &SystemColors,
        esm: &EsmContents,
        view: &View,
    ) -> Vec<(Rect, usize)> {
        let [skill, pins, level] = self.values;
        tiles.set(skill, "_value", i32::from(view.skill));
        tiles.set(pins, "_value", view.pins);
        tiles.set(level, "_value", view.level.as_str());
        let force = format!("{} [{} %]", esm.text("sForceLock", "Forcer serrure"), view.chance);
        tiles.set(self.buttons[FORCE], "string", force);
        if let Some(status) = self.status {
            tiles.set(status, "visible", view.status.is_some());
            tiles.set(status, "string", view.status.as_deref().unwrap_or(""));
        }
        let hot = tiles.draw(self.root, list, colors, Placement::default());
        hot.iter()
            .filter_map(|spot| Some((spot.rect, self.buttons.iter().position(|&b| b == spot.tile)?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn working(level: u8, skill: u8, chance: f32) -> Lockpick {
        let mut pick = Lockpick::new(1, Lock { level, key: 0 }, skill, chance);
        while pick.phase != Phase::Working {
            assert_eq!(pick.advance(DT, true), None, "on ne force pas pendant l'arrivée");
        }
        pick
    }

    /// Pèse sur le tournevis jusqu'à ce que quelque chose cède.
    fn push(pick: &mut Lockpick) -> Event {
        (0..600)
            .find_map(|_| pick.advance(DT, true).filter(|e| matches!(e, Event::PinBroke | Event::Unlocked)))
            .expect("il doit se passer quelque chose en dix secondes")
    }

    #[test]
    fn the_right_angle_opens_and_a_wrong_one_costs_a_pin() {
        let mut pick = working(50, 50, 0.5);
        pick.lean(-80.0);
        assert_eq!(push(&mut pick), Event::PinBroke);
        assert_eq!(pick.lean(0.0), None, "l'épingle suivante n'est pas encore en place");
        while pick.phase != Phase::Working {
            pick.advance(DT, false);
        }
        pick.lean(0.0);
        assert_eq!(push(&mut pick), Event::Unlocked);
        assert!((0..60).any(|_| pick.advance(DT, false) == Some(Event::Finished)));
    }

    #[test]
    fn the_cylinder_turns_further_as_the_pin_gets_closer() {
        let mut pick = working(25, 25, 0.5);
        let mut last = 0.0;
        for angle in [70.0, 45.0, 25.0, 12.0, 5.0] {
            pick.lean(angle);
            let limit = pick.limit();
            assert!(limit > last, "{angle}° : {limit} après {last}");
            last = limit;
        }
        assert_eq!(last, 1.0);
        // Un meilleur crocheteur a plus de marge sur la même serrure.
        pick.lean(15.0);
        let novice = pick.limit();
        pick.skill = 100;
        assert!(pick.limit() > novice);
    }

    /// Relâcher à temps sauve l'épingle, et la fatigue déjà prise reste.
    #[test]
    fn letting_go_saves_the_pin() {
        let mut pick = working(100, 100, 0.0);
        pick.lean(80.0);
        for _ in 0..8 {
            for _ in 0..4 {
                assert_ne!(pick.advance(DT, true), Some(Event::PinBroke));
            }
            (0..20).for_each(|_| assert_eq!(pick.advance(DT, false), None));
        }
        assert!(pick.health < 1.0 && pick.health > 0.0);
        assert_eq!(pick.turn, 0.0);
    }

    #[test]
    fn forcing_is_a_gamble_that_skill_improves() {
        let mut pick = working(50, 50, 0.5);
        assert_eq!(pick.force_chance(), 25);
        assert!(!pick.force(25.0) && pick.phase == Phase::Working);
        assert!(pick.force(24.9) && pick.phase == Phase::Open(0.0));
        assert_eq!(working(0, 100, 0.5).force_chance(), 95);
    }
}
