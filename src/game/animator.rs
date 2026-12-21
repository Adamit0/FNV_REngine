//! Choisir quelle animation un personnage joue, et passer de l'une à l'autre sans à-coup.
//!
//! [`animation`](super::animation) sait poser un squelette à un instant d'une séquence ; ce module
//! décide **laquelle**, à partir de ce que fait le personnage. Le jeu range ses déplacements par
//! groupes nommés (`mtidle`, `mtforward`, `mtfastleft`, `mtturnright`…) dans
//! `meshes\characters\_male\locomotion` : 125 fichiers, tous types d'arme confondus. Le préfixe
//! `mt` est celui des mains vides ; les autres (`1hp` pistolet, `2hr` fusil…) suivront avec les
//! armes en main.
//!
//! Le rangement mêle deux règles, relevées dans les archives :
//! - le repos et les pivots sur place sont communs à tous : `mtidle.kf`, `mtturnleft.kf` ;
//! - les pas, eux, existent par morphologie : `male\mtforward.kf`, `female\mtforward.kf`,
//!   `child\mtforward.kf` — huit chacun, quatre directions au pas et quatre en courant.
//!
//! Chaque personnage a son [`Animator`] : la séquence en cours, son propre curseur de lecture, et
//! celle qu'il quitte pendant le fondu. Un curseur partagé par toute la foule ne permettait que de
//! mélanger repos et marche selon la vitesse ; il ne pouvait pas faire démarrer une séquence au
//! moment où le personnage en change.

use std::collections::HashMap;

use crate::formats::nif::{self, Animation, NifTransform, Skeleton};
use crate::game::animation;
use crate::vfs::VirtualFileSystem;

/// Dossier des séquences de déplacement des humanoïdes.
const LOCOMOTION: &str = r"meshes\characters\_male\locomotion";

/// Durée d'un fondu d'une séquence à la suivante, en secondes.
///
/// Assez long pour qu'une jambe ne saute pas d'une pose à l'autre au démarrage, assez court pour
/// qu'un personnage qui s'arrête ne semble pas glisser encore un pas.
const FADE: f32 = 0.25;

/// En dessous de cette vitesse au sol, en unités par seconde, un personnage est à l'arrêt.
const STILL: f32 = 5.0;

/// Au-delà de cette vitesse de lacet à l'arrêt, en radians par seconde, il pivote sur place.
const PIVOT: f32 = 0.6;

/// Bornes de la cadence de lecture d'un pas. La séquence est accélérée ou ralentie pour que les
/// pieds suivent la vitesse réelle ; au-delà, mieux vaut changer d'allure que de pédaler.
const RATE: (f32, f32) = (0.6, 1.6);

/// Ce qu'un personnage fait de ses jambes : le nom de groupe du jeu, sans le préfixe d'arme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Idle,
    TurnLeft,
    TurnRight,
    Forward,
    Backward,
    Left,
    Right,
    FastForward,
    FastBackward,
    FastLeft,
    FastRight,
}

impl Group {
    pub const ALL: [Group; 11] = [
        Group::Idle,
        Group::TurnLeft,
        Group::TurnRight,
        Group::Forward,
        Group::Backward,
        Group::Left,
        Group::Right,
        Group::FastForward,
        Group::FastBackward,
        Group::FastLeft,
        Group::FastRight,
    ];

    /// Le groupe nommé comme dans les fichiers du jeu, sans préfixe d'arme, casse indifférente.
    pub fn parse(name: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.stem().eq_ignore_ascii_case(name))
    }

    /// Le nom du groupe dans les fichiers du jeu.
    fn stem(self) -> &'static str {
        match self {
            Group::Idle => "idle",
            Group::TurnLeft => "turnleft",
            Group::TurnRight => "turnright",
            Group::Forward => "forward",
            Group::Backward => "backward",
            Group::Left => "left",
            Group::Right => "right",
            Group::FastForward => "fastforward",
            Group::FastBackward => "fastbackward",
            Group::FastLeft => "fastleft",
            Group::FastRight => "fastright",
        }
    }

    /// Un groupe qui déplace le personnage : il a une allure, et sa lecture suit la vitesse.
    fn moves(self) -> bool {
        !matches!(self, Group::Idle | Group::TurnLeft | Group::TurnRight)
    }

    /// Le pas qui va dans cette direction, au pas ou en courant.
    fn heading(angle: f32, fast: bool) -> Group {
        use std::f32::consts::FRAC_PI_4;
        let (walk, run) = match angle {
            a if a.abs() <= FRAC_PI_4 => (Group::Forward, Group::FastForward),
            a if a.abs() >= 3.0 * FRAC_PI_4 => (Group::Backward, Group::FastBackward),
            a if a > 0.0 => (Group::Left, Group::FastLeft),
            _ => (Group::Right, Group::FastRight),
        };
        if fast { run } else { walk }
    }
}

/// La morphologie dont les pas dépendent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Build {
    Male,
    Female,
    Child,
}

impl Build {
    fn folder(self) -> &'static str {
        match self {
            Build::Male => "male",
            Build::Female => "female",
            Build::Child => "child",
        }
    }
}

/// Une séquence prête à jouer.
pub struct Clip {
    pub animation: Animation,
    /// Vitesse au sol qu'elle impose, en unités par seconde, lue sur la séquence elle-même (voir
    /// [`animation::stride`]). Zéro pour le repos et les pivots.
    pub pace: f32,
}

impl Clip {
    fn new(animation: Animation, skeleton: &Skeleton) -> Clip {
        let duration = animation.duration();
        let pace = match duration > 0.0 {
            true => animation::stride(skeleton, &animation) / duration,
            false => 0.0,
        };
        Clip { animation, pace }
    }
}

/// Les séquences de déplacement mains vides, par morphologie.
#[derive(Default)]
pub struct Moves {
    clips: HashMap<(Build, Group), Clip>,
}

impl Moves {
    /// Lit les séquences du jeu. Une séquence absente manque seulement à ce groupe : les autres
    /// restent jouables, et [`Moves::get`] se rabat sur l'homme puis sur le repos.
    pub fn load(vfs: &VirtualFileSystem, skeleton: &Skeleton) -> Moves {
        let mut clips = HashMap::new();
        for build in [Build::Male, Build::Female, Build::Child] {
            for group in Group::ALL {
                let path = match group.moves() {
                    true => format!(r"{LOCOMOTION}\{}\mt{}.kf", build.folder(), group.stem()),
                    false => format!(r"{LOCOMOTION}\mt{}.kf", group.stem()),
                };
                let Ok(bytes) = vfs.read(&path) else { continue };
                match nif::parse_animation(&bytes) {
                    Ok(animation) => {
                        clips.insert((build, group), Clip::new(animation, skeleton));
                    }
                    Err(e) => eprintln!("[Animation] {path} illisible : {e}"),
                }
            }
        }
        Moves { clips }
    }

    /// Construit un jeu de séquences à partir de clips déjà lus : pour les tests.
    #[cfg(test)]
    pub fn from_clips(clips: impl IntoIterator<Item = ((Build, Group), Clip)>) -> Moves {
        Moves { clips: clips.into_iter().collect() }
    }

    /// La séquence d'un groupe pour cette morphologie, celle de l'homme à défaut, le repos en
    /// dernier recours.
    pub fn get(&self, build: Build, group: Group) -> Option<&Clip> {
        self.clips
            .get(&(build, group))
            .or_else(|| self.clips.get(&(Build::Male, group)))
            .or_else(|| self.clips.get(&(build, Group::Idle)))
            .or_else(|| self.clips.get(&(Build::Male, Group::Idle)))
    }

    /// L'allure de marche en avant, en unités par seconde : celle à laquelle l'IA fait marcher les
    /// habitants. Zéro si aucune n'a été lue.
    pub fn walking_pace(&self, build: Build) -> f32 {
        self.get(build, Group::Forward).map_or(0.0, |c| c.pace)
    }

    /// Combien de séquences ont été lues.
    pub fn len(&self) -> usize {
        self.clips.len()
    }

    /// Au-delà de cette vitesse, on court : à mi-chemin entre la marche et la course.
    fn running_from(&self, build: Build) -> f32 {
        let walk = self.walking_pace(build);
        let run = self.get(build, Group::FastForward).map_or(0.0, |c| c.pace);
        match run > walk {
            true => (walk + run) / 2.0,
            false => f32::INFINITY,
        }
    }
}

/// Ce que fait le corps, dans le repère du personnage.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Motion {
    /// Vitesse au sol, en unités par seconde.
    pub speed: f32,
    /// Direction du déplacement par rapport au regard, en radians : 0 devant, positif à gauche.
    pub heading: f32,
    /// Vitesse de rotation sur soi, en radians par seconde, positive vers la gauche.
    pub turn: f32,
}

/// Une séquence en cours de lecture.
#[derive(Debug, Clone, Copy)]
struct Playing {
    group: Group,
    /// Temps écoulé dans la séquence, depuis son début.
    time: f32,
}

/// Ce qu'un personnage est en train de jouer.
#[derive(Debug, Clone)]
pub struct Animator {
    current: Playing,
    /// La séquence quittée, tant que le fondu dure, et l'avancée de ce fondu (0 à 1).
    leaving: Option<(Playing, f32)>,
    /// Un groupe imposé de l'extérieur, joué à sa cadence propre quoi que fasse le corps.
    forced: Option<Group>,
}

impl Animator {
    /// Un personnage au repos, `phase` (0 à 1) dans sa respiration : deux voisins ne respirent
    /// pas ensemble.
    pub fn new(moves: &Moves, build: Build, phase: f32) -> Animator {
        let duration = moves.get(build, Group::Idle).map_or(0.0, |c| c.animation.duration());
        Animator {
            current: Playing { group: Group::Idle, time: phase.fract() * duration },
            leaving: None,
            forced: None,
        }
    }

    /// Le groupe joué en ce moment.
    #[cfg(test)]
    pub fn group(&self) -> Group {
        self.current.group
    }

    /// Impose un groupe, ou rend le personnage à ce que fait son corps.
    pub fn force(&mut self, group: Option<Group>) {
        self.forced = group;
    }

    /// Le groupe qui correspond à ce que fait le corps.
    fn choose(moves: &Moves, build: Build, motion: Motion) -> Group {
        if motion.speed < STILL {
            return match motion.turn {
                t if t > PIVOT => Group::TurnLeft,
                t if t < -PIVOT => Group::TurnRight,
                _ => Group::Idle,
            };
        }
        Group::heading(motion.heading, motion.speed > moves.running_from(build))
    }

    /// Avance d'un pas de temps : change de séquence si le corps a changé d'allure, et fait
    /// progresser la lecture à la cadence qui empêche les pieds de patiner.
    pub fn step(&mut self, moves: &Moves, build: Build, motion: Motion, dt: f32) {
        let group = self.forced.unwrap_or_else(|| Self::choose(moves, build, motion));
        if group != self.current.group {
            // D'un pas à un autre, on garde l'avancée dans le cycle : le pied qui était devant le
            // reste, et le fondu ne croise pas deux jambes. Vers le repos, on repart du début.
            let progress = match group.moves() && self.current.group.moves() {
                true => fraction(moves, build, self.current),
                false => 0.0,
            };
            let duration = moves.get(build, group).map_or(0.0, |c| c.animation.duration());
            let entering = Playing { group, time: progress * duration };
            self.leaving = Some((std::mem::replace(&mut self.current, entering), 0.0));
        }

        let rate = |playing: Playing| match moves.get(build, playing.group) {
            Some(clip) if playing.group.moves() && clip.pace > 0.0 && self.forced.is_none() => {
                (motion.speed / clip.pace).clamp(RATE.0, RATE.1)
            }
            _ => 1.0,
        };
        let current_rate = rate(self.current);
        advance(moves, build, &mut self.current, dt * current_rate);
        if let Some((leaving, fade)) = &mut self.leaving {
            let leaving_rate = rate(*leaving);
            advance(moves, build, leaving, dt * leaving_rate);
            *fade += dt / FADE;
            if *fade >= 1.0 {
                self.leaving = None;
            }
        }
    }

    /// La pose locale du squelette en ce moment, fondu compris.
    pub fn pose(&self, moves: &Moves, build: Build, skeleton: &Skeleton) -> Vec<NifTransform> {
        let sample = |playing: Playing| match moves.get(build, playing.group) {
            Some(clip) => animation::local_pose(skeleton, &clip.animation, clip.animation.start + playing.time),
            None => skeleton.bones.iter().map(|b| b.rest).collect(),
        };
        let current = sample(self.current);
        match self.leaving {
            Some((leaving, fade)) => animation::blend(&sample(leaving), &current, smooth(fade)),
            None => current,
        }
    }
}

/// Où en est une lecture dans son cycle, de 0 à 1.
fn fraction(moves: &Moves, build: Build, playing: Playing) -> f32 {
    match moves.get(build, playing.group).map(|c| c.animation.duration()) {
        Some(duration) if duration > 0.0 => (playing.time / duration).fract(),
        _ => 0.0,
    }
}

/// Fait progresser une lecture et la boucle sur sa durée.
fn advance(moves: &Moves, build: Build, playing: &mut Playing, by: f32) {
    let duration = moves.get(build, playing.group).map_or(0.0, |c| c.animation.duration());
    playing.time = match duration > 0.0 {
        true => (playing.time + by).rem_euclid(duration),
        false => 0.0,
    };
}

/// Adoucit un fondu linéaire : la pose quitte la première et rejoint la seconde sans cassure.
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un clip vide d'une durée donnée, qui impose une allure donnée.
    fn clip(duration: f32, pace: f32) -> Clip {
        Clip { animation: Animation { name: String::new(), start: 0.0, stop: duration, tracks: Vec::new() }, pace }
    }

    fn moves() -> Moves {
        Moves::from_clips([
            ((Build::Male, Group::Idle), clip(4.0, 0.0)),
            ((Build::Male, Group::TurnLeft), clip(1.0, 0.0)),
            ((Build::Male, Group::Forward), clip(1.2, 85.0)),
            ((Build::Male, Group::Left), clip(1.2, 80.0)),
            ((Build::Male, Group::FastForward), clip(0.8, 354.0)),
            ((Build::Female, Group::Forward), clip(1.0, 90.0)),
        ])
    }

    fn walking(speed: f32, heading: f32) -> Motion {
        Motion { speed, heading, turn: 0.0 }
    }

    #[test]
    fn picks_the_group_from_speed_direction_and_turn() {
        let m = moves();
        let pick = |motion| Animator::choose(&m, Build::Male, motion);
        assert_eq!(pick(Motion::default()), Group::Idle);
        assert_eq!(pick(Motion { turn: 1.5, ..Motion::default() }), Group::TurnLeft);
        assert_eq!(pick(Motion { turn: -1.5, ..Motion::default() }), Group::TurnRight);
        assert_eq!(pick(walking(85.0, 0.0)), Group::Forward);
        assert_eq!(pick(walking(85.0, 1.5)), Group::Left);
        assert_eq!(pick(walking(85.0, -1.5)), Group::Right);
        assert_eq!(pick(walking(85.0, 3.0)), Group::Backward);
        // Course au-delà de la mi-chemin entre 85 et 354 u/s.
        assert_eq!(pick(walking(200.0, 0.0)), Group::Forward);
        assert_eq!(pick(walking(250.0, 0.0)), Group::FastForward);
    }

    #[test]
    fn falls_back_to_the_male_clip_then_to_idle() {
        let m = moves();
        assert_eq!(m.get(Build::Female, Group::Forward).unwrap().pace, 90.0);
        assert_eq!(m.get(Build::Female, Group::Left).unwrap().pace, 80.0);
        assert_eq!(m.get(Build::Child, Group::Backward).unwrap().animation.duration(), 4.0);
    }

    #[test]
    fn fades_into_a_new_group_then_drops_the_old_one() {
        let m = moves();
        let mut animator = Animator::new(&m, Build::Male, 0.0);
        animator.step(&m, Build::Male, walking(85.0, 0.0), 0.1);
        assert_eq!(animator.group(), Group::Forward);
        assert!(animator.leaving.is_some(), "le repos se fond dans la marche");
        for _ in 0..3 {
            animator.step(&m, Build::Male, walking(85.0, 0.0), 0.1);
        }
        assert!(animator.leaving.is_none(), "après {FADE} s, le repos est quitté");
    }

    #[test]
    fn keeps_the_stride_phase_from_one_step_to_another() {
        let m = moves();
        let mut animator = Animator::new(&m, Build::Male, 0.0);
        animator.step(&m, Build::Male, walking(85.0, 0.0), 0.0);
        animator.step(&m, Build::Male, walking(85.0, 0.0), 0.6);
        // À mi-cycle de la marche (0,6 s sur 1,2 s), le pas de côté reprend à mi-cycle aussi.
        animator.step(&m, Build::Male, walking(80.0, 1.5), 0.0);
        assert_eq!(animator.group(), Group::Left);
        assert!((animator.current.time - 0.6).abs() < 1e-4);
    }

    #[test]
    fn plays_steps_at_the_speed_of_the_feet() {
        let m = moves();
        let mut animator = Animator::new(&m, Build::Male, 0.0);
        animator.step(&m, Build::Male, walking(85.0, 0.0), 0.0);
        // À 102 u/s pour une séquence à 85 u/s, la lecture va 1,2 fois plus vite.
        animator.step(&m, Build::Male, walking(102.0, 0.0), 0.5);
        assert!((animator.current.time - 0.6).abs() < 1e-4);
    }

    /// Toutes les séquences de déplacement du jeu, sur le vrai squelette : à chaque instant, le
    /// corps reste debout (la tête au-dessus des pieds, à hauteur d'homme) et ne se disloque pas ;
    /// pendant un pas, les pieds bougent vraiment, dans le sens du pas.
    #[test]
    #[ignore = "nécessite les données Steam de Fallout New Vegas"]
    fn installed_moves_keep_a_body_standing() {
        let data = std::path::Path::new("C:/Program Files (x86)/Steam/steamapps/common/Fallout New Vegas/Data");
        let vfs = VirtualFileSystem::mount(data.to_path_buf()).unwrap();
        let skeleton = nif::parse_skeleton(&vfs.read(crate::render::world::SKELETON_MESH).unwrap()).unwrap();
        let moves = Moves::load(&vfs, &skeleton);
        assert_eq!(moves.len(), 33, "onze groupes pour chacune des trois morphologies");
        let bone = |name: &str| skeleton.find(name).unwrap();
        let (head, left, right) = (bone("Bip01 Head"), bone("Bip01 L Foot"), bone("Bip01 R Foot"));
        // Le cap du bassin, vu d'en haut : l'axe X de `Bip01 NonAccum` dans le plan du sol.
        let hips = bone("Bip01 NonAccum");
        let heading = |world: &[NifTransform]| {
            let r = world[hips].rotation;
            r[1][0].atan2(r[0][0])
        };
        let idle = moves.get(Build::Male, Group::Idle).unwrap();
        let facing = heading(&skeleton.to_world(&animation::local_pose(&skeleton, &idle.animation, idle.animation.start)));

        for build in [Build::Male, Build::Female, Build::Child] {
            for group in Group::ALL {
                let clip = moves.get(build, group).unwrap();
                // L'amplitude du pas : le plus grand débattement d'un pied, d'avant en arrière ou de
                // côté — les pas de côté du jeu croisent les jambes autant qu'ils les écartent.
                let mut feet = [(f32::MAX, f32::MIN); 4];
                for step in 0..=12 {
                    let time = clip.animation.start + clip.animation.duration() * step as f32 / 12.0;
                    let world = skeleton.to_world(&animation::local_pose(&skeleton, &clip.animation, time));
                    let (h, l, r) = (world[head].translation, world[left].translation, world[right].translation);
                    let height = h[2] - l[2].min(r[2]);
                    assert!(
                        (80.0..140.0).contains(&height),
                        "{build:?} {group:?} à {time:.2} s : tête à {height:.0} u au-dessus des pieds"
                    );
                    // Qui avance ou recule garde le cap du repos. Pas ceux qui pivotent, ni ceux qui
                    // courent de côté : ceux-là tournent les hanches vers où ils vont (101° pour
                    // `mtfastleft`) et ramènent le buste devant.
                    let straight = matches!(
                        group,
                        Group::Idle | Group::Forward | Group::Backward | Group::FastForward | Group::FastBackward
                    );
                    let turn = (heading(&world) - facing + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                        - std::f32::consts::PI;
                    assert!(!straight || turn.abs() < 0.6, "{build:?} {group:?} à {time:.2} s : bassin tourné de {:.0}°", turn.to_degrees());
                    for p in [h, l, r] {
                        assert!(p[0].hypot(p[1]) < 120.0, "{build:?} {group:?} : un os s'écarte de {p:?}");
                    }
                    for (range, value) in feet.iter_mut().zip([l[0], l[1], r[0], r[1]]) {
                        *range = (range.0.min(value), range.1.max(value));
                    }
                }
                let stride = feet.iter().map(|(low, high)| high - low).fold(0.0, f32::max);
                if group.moves() {
                    assert!(clip.pace > 30.0, "{build:?} {group:?} : allure {:.0} u/s", clip.pace);
                    assert!(stride > 15.0, "{build:?} {group:?} : les pieds ne bougent que de {stride:.0} u");
                }
            }
        }
    }
}
