//! La discrétion : s'accroupir, être repéré ou non, être cherché quand on a échappé aux regards.
//!
//! Le plugin donne les réglages du calcul (`fSneakBaseValue` −35, `fSneakSkillMult` 0,5,
//! `fSneakLightMult` 1,4, `fSneakMaxDistance` 2500…), pas la formule, qui est dans l'exécutable. Celle
//! d'ici est une approximation bâtie sur ces noms : ce qu'on voit et ce qu'on entend du joueur
//! s'affaiblissent avec la distance, et l'écart des compétences fait le reste. Au-dessus de zéro, on
//! est repéré.
//!
//! Debout, rien ne change : on est vu dès qu'on est dans le champ de quelqu'un. Accroupi, chacun fait
//! son calcul ; un ennemi qui ne trouve plus le joueur va là où il l'a vu, cherche autour, puis renonce.

use std::collections::{HashMap, HashSet};

use crate::App;
use crate::formats::esm::EsmContents;
use crate::game::player::Mode;

/// Les yeux accroupi, rapportés à la hauteur debout : la tête de `sneakmtidle.kf` est à 61 unités du
/// sol, celle de `mtidle.kf` à 111.
pub(crate) const CROUCHED: f32 = 0.55;
/// Le temps de se baisser ou de se relever, en secondes.
const BENDING: f32 = 0.25;
/// La lumière d'un midi dehors, celle sur laquelle le rendu règle aussi son exposition.
const NOON: f32 = 0.46;
/// Le noir n'est jamais complet : ce qui reste visible dans l'ombre la plus épaisse.
const GLOOM: f32 = 0.35;
/// Ce que vaut le plein jour, avant `fSneakLightMult`. Réglé pour qu'à 30 de Discrétion on soit
/// repéré de face à 1200 unités dans une pièce bien éclairée, et à 900 avec 50.
const DAYLIGHT: f32 = 50.0;
/// Le bruit d'un coup de feu, selon l'arme (`VNAM`) : bruyante, normale, silencieuse. La dernière est
/// `iSoundLevelSilent` ; les deux autres ne sont pas dans le plugin et sont des estimations.
const LOUDNESS: [f32; 3] = [100.0, 50.0, 10.0];
/// Combien de temps un coup de feu s'entend.
const ECHO: f32 = 1.0;
/// La compétence de ceux qui guettent : celle d'un habitant ordinaire, faute de lire la leur.
const WATCHFULNESS: f32 = 15.0;
/// Le temps passé à chaque endroit fouillé.
const SEARCH: f32 = 6.0;

/// Où en est le joueur accroupi : ce que dit le HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Alert {
    #[default]
    Hidden,
    /// Quelqu'un le voit, sans lui vouloir de mal.
    Detected,
    /// On le cherche.
    Caution,
    /// Un ennemi le voit.
    Danger,
}

impl Alert {
    fn judge(hostile_sees: bool, sought: bool, seen: bool) -> Alert {
        match (hostile_sees, sought, seen) {
            (true, ..) => Alert::Danger,
            (_, true, _) => Alert::Caution,
            (_, _, true) => Alert::Detected,
            _ => Alert::Hidden,
        }
    }

    /// Le texte du jeu, crochets compris. Le quatrième n'est pas dans le plugin français.
    fn label(self, esm: &EsmContents) -> &str {
        match self {
            Alert::Hidden => esm.text("sSneakHidden", "[CACHÉ]"),
            Alert::Detected => esm.text("sSneakDetected", "[DÉTECTÉ]"),
            Alert::Caution => esm.text("sSneakCaution", "[PRUDENCE]"),
            Alert::Danger => esm.text("sSneakDanger", "[DANGER]"),
        }
    }
}

/// Un ennemi qui a perdu le joueur de vue.
#[derive(Debug, Clone, Copy)]
struct Lost {
    /// Depuis combien de temps.
    since: f32,
    /// Où il l'a vu pour la dernière fois.
    last: [f32; 3],
}

/// Ce que le moteur retient de la discrétion du joueur.
#[derive(Debug, Default)]
pub(crate) struct Stealth {
    /// Il veut être accroupi.
    pub on: bool,
    /// Où en est le mouvement, de 0 debout à 1 accroupi.
    pub level: f32,
    pub alert: Alert,
    /// Le bruit de la dernière détonation, et le temps qu'elle s'entend encore.
    noise: (f32, f32),
    speed: f32,
    light: f32,
    lost: HashMap<u32, Lost>,
}

/// Ce que quelqu'un perçoit du joueur accroupi.
#[derive(Debug, Clone, Copy)]
struct Glimpse {
    distance: f32,
    outdoors: bool,
    /// Le joueur est dans son champ, et rien ne les sépare.
    seen: bool,
    /// Rien ne les sépare.
    open: bool,
    /// De 0, le noir, à 1, midi.
    light: f32,
    /// Le bruit des pas, zéro immobile.
    steps: f32,
    noise: f32,
    skill: f32,
}

/// Les réglages du plugin.
struct Rules<'a>(&'a EsmContents);

impl Rules<'_> {
    /// Le bruit des pas : celui des bottes, une fois et demie en courant.
    fn steps(&self, speed: f32, running_from: f32) -> f32 {
        let boots = self.0.setting("fSneakBootWeightBase", 12.0);
        match speed {
            s if s < 5.0 => 0.0,
            s if s < running_from => boots,
            _ => boots * self.0.setting("fSneakRunningMult", 1.5),
        }
    }

    /// De combien le joueur se trahit : repéré au-dessus de zéro.
    fn notice(&self, glimpse: &Glimpse) -> f32 {
        let set = |name: &str, fallback: f32| self.0.setting(name, fallback);
        let far = set("fSneakMaxDistance", 2500.0) * if glimpse.outdoors { set("fSneakExteriorDistanceMult", 2.0) } else { 1.0 };
        let near = (1.0 - glimpse.distance / far.max(1.0)).clamp(0.0, 1.0);
        let sight = match glimpse.seen {
            true => (GLOOM + (1.0 - GLOOM) * glimpse.light.clamp(0.0, 1.0)) * DAYLIGHT * set("fSneakLightMult", 1.4),
            false => 0.0,
        };
        let through = if glimpse.open { 1.0 } else { set("fSneakSoundLosMult", 0.1) };
        let sound = (glimpse.steps + glimpse.noise * set("fSneakActionMult", 2.0)) * through;
        (sight + sound) * near + set("fSneakBaseValue", -35.0) + set("fSneakSkillMult", 0.5) * (WATCHFULNESS - glimpse.skill)
    }
}

/// Où chercher quelqu'un qu'on a perdu depuis `since` secondes : d'abord où on l'a vu, puis autour, de
/// plus en plus loin. Rien quand il est temps de renoncer.
fn search_point(lost: Lost, seed: u32, rings: [f32; 2]) -> Option<[f32; 3]> {
    let turn = (lost.since / SEARCH) as usize;
    let Some(ring) = turn.checked_sub(1) else { return Some(lost.last) };
    let radius = rings.get(ring)?;
    let angle = (seed.wrapping_mul(0x9E37_79B1) >> 16) as f32 / 65536.0 * std::f32::consts::TAU + ring as f32 * 2.4;
    Some([lost.last[0] + angle.cos() * radius, lost.last[1] + angle.sin() * radius, lost.last[2]])
}

impl App {
    /// La touche du jeu : s'accroupir, ou se relever.
    pub(crate) fn toggle_sneaking(&mut self) {
        self.stealth.on = !self.stealth.on && self.can_sneak();
        println!("[Discrétion] {}.", if self.stealth.on { "Accroupi" } else { "Debout" });
    }

    /// Reposer la caméra à la bonne hauteur dès la première image, sans bruit de pas.
    pub(crate) fn resume_sneaking(&mut self, wanted: bool) {
        self.stealth.on = wanted && self.can_sneak();
        self.stealth.level = if self.stealth.on { 1.0 } else { 0.0 };
        self.scene.machine.set_sneaking(self.stealth.on);
    }

    fn can_sneak(&self) -> bool {
        self.player.mode == Mode::FirstPerson && !self.player.swimming && self.seated.is_none() && self.wake.is_none() && self.character.health > 0.0
    }

    /// Une porte ou une sauvegarde peut afficher le monde avant le premier pas.
    pub(crate) fn arrival_eye(&self) -> [f32; 3] {
        let mut movement = self.scene.movement;
        if self.player.mode == Mode::FirstPerson {
            movement.eye_height *= self.stature();
        }
        self.player.eye(&movement)
    }

    /// La part de sa hauteur qu'il reste au joueur : 1 debout, moins accroupi.
    pub(crate) fn stature(&self) -> f32 {
        1.0 - (1.0 - CROUCHED) * self.stealth.level
    }

    /// La poitrine du joueur : ce que visent et cherchent les autres.
    pub(crate) fn chest(&self) -> [f32; 3] {
        let feet = self.player.feet;
        [feet[0], feet[1], feet[2] + self.scene.movement.eye_height * self.stature() * 0.75]
    }

    /// Une arme vient de tirer.
    pub(crate) fn make_noise(&mut self, sound_level: u8) {
        self.stealth.noise = (LOUDNESS[usize::from(sound_level).min(2)], ECHO);
    }

    /// Une image : le corps se baisse ou se relève, le bruit retombe.
    pub(crate) fn tick_stealth(&mut self, dt: f32) {
        self.stealth.on &= self.can_sneak();
        let goal = if self.stealth.on { 1.0 } else { 0.0 };
        let step = dt / BENDING;
        self.stealth.level += (goal - self.stealth.level).clamp(-step, step);
        self.stealth.noise.1 -= dt;
        if self.stealth.noise.1 <= 0.0 {
            self.stealth.noise.0 = 0.0;
        }
        if dt > 0.0 {
            let feet = self.player.feet;
            self.stealth.speed = (feet[0] - self.last_feet[0]).hypot(feet[1] - self.last_feet[1]) / dt;
        }
        self.scene.machine.set_sneaking(self.stealth.on);
    }

    /// La lumière qui tombe sur le joueur, de 0 à 1 : l'ambiance et le soleil dehors, l'ambiance et
    /// les lampes à portée sous un toit. Les murs ne l'arrêtent pas, c'est une estimation.
    pub(crate) fn measure_light(&mut self) {
        let chest = self.chest();
        let luminance = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let ambient = match self.scene.interiors.get(&self.scene.here) {
            Some(room) => luminance(room.atmosphere.ambient),
            None => {
                let sky = self.scene.sky.atmosphere();
                luminance(sky.ambient) + luminance(sky.sunlight) * 0.4 * sky.daylight()
            }
        };
        let lamps = self.scene.lights_of(self.scene.here).iter().fold(0.0, |sum, lamp| {
            let far = (0..3).map(|k| (lamp.position[k] - chest[k]).powi(2)).sum::<f32>().sqrt();
            let reach = (1.0 - far / lamp.radius.max(1.0)).max(0.0);
            sum + luminance(lamp.color) * reach * reach
        });
        self.stealth.light = ((ambient + lamps) / NOON).min(1.0);
    }

    /// Quelqu'un repère-t-il le joueur accroupi ? `facing` : le joueur est dans son champ de vision.
    pub(crate) fn gives_away(&self, distance: f32, facing: bool, open: bool) -> bool {
        let rules = Rules(&self.scene.contents);
        let movement = &self.scene.movement;
        let glimpse = Glimpse {
            distance,
            outdoors: self.scene.here == 0,
            seen: facing && open,
            open,
            light: self.stealth.light,
            steps: rules.steps(self.stealth.speed, movement.walk * 1.5),
            noise: self.stealth.noise.0,
            skill: self.scene.machine.player().values.get(&42).copied().unwrap_or(0.0),
        };
        rules.notice(&glimpse) > 0.0
    }

    /// Après chaque relevé des regards : ce que le HUD annonce.
    pub(crate) fn judge_alert(&mut self, watchers: &HashSet<u32>) {
        let machine = &self.scene.machine;
        let player = machine.player_form();
        let foe = |who: u32| machine.combat_target(who) == Some(player) || machine.hostile_to_player(who);
        // Celui qui vient de perdre le joueur ne le cherche qu'à l'image suivante : le danger ne
        // retombe donc jamais d'un coup.
        let sought = !self.stealth.lost.is_empty() || self.stealth.alert == Alert::Danger;
        let alert = Alert::judge(watchers.iter().any(|&who| foe(who)), sought, !watchers.is_empty());
        if self.stealth.on && alert != self.stealth.alert {
            println!("[Discrétion] {alert:?}, {} regard(s), lumière {:.2}.", watchers.len(), self.stealth.light);
        }
        self.stealth.alert = alert;
    }

    /// Ce que le HUD écrit quand on est accroupi.
    pub(crate) fn stealth_label(&self) -> Option<String> {
        self.stealth.on.then(|| self.stealth.alert.label(&self.scene.contents).to_string())
    }

    /// Ce que fait un ennemi qui ne voit plus le joueur : où il va le chercher, ou `Err` s'il renonce.
    /// `None` tant qu'il le voit.
    pub(crate) fn seek(&mut self, actor: u32, dt: f32) -> Result<Option<[f32; 3]>, ()> {
        let player = self.scene.machine.player_form();
        if !self.stealth.on || self.scene.machine.spots(actor, player) {
            self.stealth.lost.remove(&actor);
            return Ok(None);
        }
        let last = self.chest();
        let lost = self.stealth.lost.entry(actor).or_insert(Lost { since: 0.0, last });
        lost.since += dt;
        let data = &self.scene.contents;
        let rings = match self.scene.here {
            0 => [data.setting("fCombatSearchExteriorMinRadius", 512.0), data.setting("fCombatSearchExteriorMediumRadius", 1024.0)],
            _ => [data.setting("fCombatSearchInteriorMinRadius", 256.0), data.setting("fCombatSearchInteriorMediumRadius", 512.0)],
        };
        match search_point(*lost, actor, rings) {
            Some(point) => Ok(Some(point)),
            None => {
                self.stealth.lost.remove(&actor);
                println!("[Discrétion] 0x{actor:08X} renonce à chercher le joueur.");
                Err(())
            }
        }
    }

    /// Ceux qui ne se battent plus ne cherchent plus.
    pub(crate) fn forget_searches(&mut self, fighting: &HashSet<u32>) {
        self.stealth.lost.retain(|actor, _| fighting.contains(actor));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glimpse(distance: f32, skill: f32) -> Glimpse {
        Glimpse { distance, outdoors: false, seen: true, open: true, light: 1.0, steps: 12.0, noise: 0.0, skill }
    }

    fn notice(glimpse: Glimpse) -> f32 {
        Rules(&EsmContents::default()).notice(&glimpse)
    }

    #[test]
    fn distance_darkness_and_skill_hide_the_player() {
        assert!(notice(glimpse(1100., 30.)) > 0.);
        assert!(notice(glimpse(1300., 30.)) < 0.);
        assert!(notice(glimpse(1100., 60.)) < 0., "la compétence");
        assert!(notice(Glimpse { light: 0.1, ..glimpse(600., 30.) }) < 0., "l'ombre");
        assert!(notice(Glimpse { outdoors: true, ..glimpse(1300., 30.) }) > 0., "dehors, on voit deux fois plus loin");
    }

    #[test]
    fn crouching_is_restored_at_once_unless_the_player_cannot_sneak() {
        let mut app = App::new(crate::Options::default());
        app.player.mode = Mode::FirstPerson;
        app.character.health = 100.;
        app.player.feet = [3., 5., 100.];
        app.scene.movement.eye_height = 60.;
        app.resume_sneaking(true);
        assert!(app.stealth.on);
        assert_eq!(app.arrival_eye(), [3., 5., 100. + 60. * CROUCHED]);
        assert_eq!(app.stature(), CROUCHED);
        app.resume_sneaking(false);
        assert!(!app.stealth.on);
        assert_eq!(app.stature(), 1.);
        app.player.swimming = true;
        app.resume_sneaking(true);
        assert!(!app.stealth.on);
        app.player.swimming = false;
        app.player.mode = Mode::God;
        app.resume_sneaking(true);
        assert!(!app.stealth.on);
        assert_eq!(app.arrival_eye(), [3., 5., 160.]);
    }

    #[test]
    fn a_shot_is_heard_from_behind_but_not_steps() {
        let behind = Glimpse { seen: false, ..glimpse(300., 30.) };
        assert!(notice(behind) < 0.);
        assert!(notice(Glimpse { noise: LOUDNESS[0], ..behind }) > 0.);
        assert!(notice(Glimpse { noise: LOUDNESS[2], ..behind }) < 0., "une arme silencieuse");
        assert!(notice(Glimpse { noise: LOUDNESS[0], open: false, ..behind }) < 0., "derrière un mur");
    }

    #[test]
    fn running_is_louder_and_standing_still_is_silent() {
        let data = EsmContents::default();
        let steps = |speed| Rules(&data).steps(speed, 115.);
        assert_eq!([0., 60., 200.].map(steps), [0., 12., 18.]);
    }

    #[test]
    fn a_search_starts_in_the_restored_scene_without_echoes_from_the_last() {
        let mut app = App::new(crate::Options::default());
        app.stealth.on = true;
        app.player.feet = [44000., 900., 32.];
        app.make_noise(0);
        let outside = app.chest();
        assert_eq!(app.seek(7, 0.1), Ok(Some(outside)));

        app.begin_restore();
        app.scene.here = 42;
        app.stealth.on = true;
        app.player.feet = [-160., 40., 0.];
        let inside = app.chest();
        assert_eq!(app.seek(7, 0.1), Ok(Some(inside)));
        assert_eq!(app.stealth.noise.0, 0.0);
    }

    #[test]
    fn a_search_starts_where_the_player_was_seen_then_widens_and_ends() {
        let at = |since| search_point(Lost { since, last: [100., 0., 5.] }, 7, [256., 512.]);
        assert_eq!(at(1.), Some([100., 0., 5.]));
        let away = |p: [f32; 3]| (p[0] - 100.).hypot(p[1]).round();
        assert_eq!(at(SEARCH * 1.5).map(away), Some(256.));
        assert_eq!(at(SEARCH * 2.5).map(away), Some(512.));
        assert_eq!(at(SEARCH * 3.1), None, "deux fouilles, comme iCombatTargetLostRemoveSearchCount");
    }

    #[test]
    fn the_worst_news_wins() {
        assert_eq!(Alert::judge(true, true, true), Alert::Danger);
        assert_eq!(Alert::judge(false, true, true), Alert::Caution);
        assert_eq!(Alert::judge(false, false, true), Alert::Detected);
        assert_eq!(Alert::judge(false, false, false), Alert::Hidden);
    }
}
