//! Un geste en train de se jouer, et le corps du joueur quand une scène le prend en main.
//!
//! Un geste (`IDLE`) est une séquence, une boucle au milieu et des repères datés. Sur les 4 repères
//! qui comptent, `StartLoop` et `EndLoop` bornent la boucle — de 4,9 à 10,8 s sur les 12 s où le
//! joueur tient le Reflectron — et `Sound: NPCDocMPlyrSitUp` nomme un bruit à faire entendre.
//!
//! Le corps du joueur, lui, sert à une seule chose : dire où sont ses yeux. Les séquences du réveil
//! portent une piste `Camera1st`, l'os où le jeu accroche la caméra en vue subjective. C'est elle
//! qui se redresse, vacille et se lève : rien de ce mouvement n'est inventé ici.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::formats::esm::gestures::Gestures;
use crate::formats::nif::{self, NifTransform, Skeleton};
use crate::game::animation;
use crate::game::animator::{self, Clip, FIRST_PERSON};
use crate::vfs::VirtualFileSystem;

/// Une séquence jouée du début à la fin, avec sa boucle.
#[derive(Clone)]
pub struct Gesture {
    pub clip: Arc<Clip>,
    /// Où en est la lecture, depuis le début de la séquence.
    pub time: f32,
    /// Depuis quand le geste dure, boucles comprises.
    pub age: f32,
    /// Les bornes de la boucle, et combien de tours il lui reste — `None` : sans fin.
    lap: (f32, f32),
    left: Option<u8>,
}

impl Gesture {
    /// `loops` : combien de fois rejouer la boucle, 255 pour ne jamais en sortir.
    pub fn new(clip: Arc<Clip>, loops: u8) -> Self {
        let animation = &clip.animation;
        let mark = |name: &str| {
            let key = animation.text_keys.iter().find(|(_, text)| text.trim().eq_ignore_ascii_case(name))?;
            Some((key.0 - animation.start).clamp(0.0, animation.duration()))
        };
        let lap = (mark("startloop").unwrap_or(0.0), mark("endloop").unwrap_or(animation.duration()));
        Self { clip, time: 0.0, age: 0.0, lap, left: (loops != 255).then_some(loops) }
    }

    pub fn duration(&self) -> f32 {
        self.clip.animation.duration()
    }

    pub fn finished(&self) -> bool {
        self.time >= self.duration()
    }

    /// Ce qu'il reste avant la fin, ou l'infini tant que la boucle tourne.
    pub fn remaining(&self) -> f32 {
        match self.left {
            Some(0) => self.duration() - self.time,
            _ if self.lap.1 > self.lap.0 => f32::INFINITY,
            _ => self.duration() - self.time,
        }
    }

    /// Laisse finir la boucle en cours : le geste va vers sa fin.
    pub fn release(&mut self) {
        self.left = Some(0);
    }

    /// Avance la lecture, et rend les bruits que la séquence vient de commander.
    pub fn advance(&mut self, dt: f32) -> Vec<String> {
        let before = self.time;
        self.age += dt;
        self.time += dt;
        let (from, to) = self.lap;
        let mut heard = self.sounds(before, self.time, self.age <= dt);
        if self.left != Some(0) && to > from && self.time >= to {
            self.time = from + (self.time - to).min(to - from);
            self.left = self.left.map(|n| n - 1);
            heard.extend(self.sounds(from, self.time, false));
        }
        self.time = self.time.min(self.duration());
        heard
    }

    fn sounds(&self, before: f32, after: f32, starting: bool) -> Vec<String> {
        let start = self.clip.animation.start;
        self.clip
            .animation
            .text_keys
            .iter()
            .filter(|(at, _)| (at - start > before || (starting && at - start >= 0.0)) && at - start <= after)
            .filter_map(|(_, text)| {
                let text = text.trim();
                let head = text.get(..6).filter(|head| head.eq_ignore_ascii_case("sound:"))?;
                Some(text[head.len()..].trim().to_string())
            })
            .filter(|name| !name.is_empty())
            .collect()
    }
}

/// D'où regarde le joueur, et l'inclinaison de sa tête.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub eye: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
}

impl View {
    pub fn yaw(&self) -> f32 {
        self.forward[1].atan2(self.forward[0])
    }

    pub fn pitch(&self) -> f32 {
        self.forward[2].clamp(-1.0, 1.0).asin()
    }

    /// Une vue entre deux autres.
    pub fn toward(&self, other: &View, t: f32) -> View {
        let mix = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t);
        View {
            eye: mix(self.eye, other.eye),
            forward: normalize(mix(self.forward, other.forward)),
            up: normalize(mix(self.up, other.up)),
        }
    }

    /// Tourne le regard dans le repère de la tête : `yaw` vers la gauche, `pitch` vers le haut.
    pub fn turned(&self, yaw: f32, pitch: f32) -> View {
        let right = cross(self.forward, self.up);
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        let level = |a: [f32; 3], x: f32, b: [f32; 3], y: f32| std::array::from_fn(|c| a[c] * x + b[c] * y);
        let ahead: [f32; 3] = level(self.forward, cy, right, -sy);
        View {
            eye: self.eye,
            forward: normalize(level(ahead, cp, self.up, sp)),
            up: normalize(level(self.up, cp, ahead, -sp)),
        }
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let length = v.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-6);
    v.map(|c| c / length)
}

/// Le corps du joueur, tenu par un paquet d'IA le temps d'une scène.
pub struct Body {
    skeleton: Skeleton,
    camera: usize,
    /// L'avant et le haut de l'os de la caméra, dans son propre repère, lus au repos.
    axes: ([f32; 3], [f32; 3]),
    /// Où il est posé : le marqueur de la scène.
    root: NifTransform,
    clips: HashMap<u32, Option<Arc<Clip>>>,
    package: u32,
    gesture: Option<(u32, Gesture)>,
    next: VecDeque<u32>,
}

impl Body {
    /// Pose le corps sur un marqueur. `yaw` est celui du plugin, en radians.
    pub fn new(vfs: &VirtualFileSystem, position: [f32; 3], yaw: f32) -> Option<Self> {
        let bytes = vfs.read(&format!(r"{FIRST_PERSON}\skeleton.nif")).ok()?;
        let skeleton = nif::parse_skeleton(&bytes).ok()?;
        let camera = skeleton.find("Camera1st")?;
        // Le personnage regarde vers +Y, le ciel en +Z. Ce que valent ces deux directions dans le
        // repère de l'os se lit sur la pose de repos : la transposée de sa rotation.
        let rest = skeleton.rest_pose()[camera].rotation;
        let local = |axis: usize| std::array::from_fn(|c| rest[axis][c]);
        // Un lacet du plugin tourne dans le sens horaire vu du dessus.
        let (s, c) = yaw.sin_cos();
        let root = NifTransform {
            rotation: [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]],
            translation: position,
            scale: 1.0,
        };
        Some(Self {
            axes: (local(1), local(2)),
            skeleton,
            camera,
            root,
            clips: HashMap::new(),
            package: 0,
            gesture: None,
            next: VecDeque::new(),
        })
    }

    /// Confie le corps à un paquet, ou le rend au joueur si `package` vaut 0 : la séquence en cours
    /// va alors à sa fin.
    ///
    /// Un paquet joue son geste de début, puis attend sur celui de sa liste qui boucle sans fin. Un
    /// geste de liste qui ne boucle pas est écarté : `VCG01PlayerSection2` lève le joueur, et sa
    /// liste le recoucherait pour le rasseoir si la quête tardait à reprendre la main. Le redonner alors qu'il court déjà joue
    /// son geste de changement : `VCG01` le fait exprès, 3,25 s après s'être redressé, pour passer du
    /// mouvement à la boucle où le joueur reste assis au bord du lit.
    pub fn follow(&mut self, package: u32, gestures: &Gestures, vfs: &VirtualFileSystem) {
        let again = package != 0 && package == self.package;
        self.package = package;
        let Some(routine) = gestures.routines.get(&package) else {
            self.next.clear();
            if let Some((_, gesture)) = &mut self.gesture {
                gesture.release();
            }
            return;
        };
        let first = if again { routine.change } else { routine.begin };
        let waits = |form: &&u32| gestures.idles.get(form).is_some_and(|idle| idle.endless());
        self.next = std::iter::once(first).filter(|&f| f != 0).chain(routine.pastime.idles.iter().filter(waits).copied()).collect();
        self.play_next(gestures, vfs);
    }

    fn play_next(&mut self, gestures: &Gestures, vfs: &VirtualFileSystem) {
        while let Some(form) = self.next.pop_front() {
            let Some(idle) = gestures.idles.get(&form) else { continue };
            let skeleton = &self.skeleton;
            let clip = self
                .clips
                .entry(form)
                .or_insert_with(|| animator::read_clip(vfs, skeleton, &idle.path).map(Arc::new));
            if let Some(clip) = clip {
                self.gesture = Some((form, Gesture::new(clip.clone(), idle.loops.1)));
                return;
            }
        }
    }

    /// Avance la séquence, et rend les bruits qu'elle commande.
    pub fn advance(&mut self, dt: f32, gestures: &Gestures, vfs: &VirtualFileSystem) -> Vec<String> {
        let Some((_, gesture)) = &mut self.gesture else { return Vec::new() };
        let heard = gesture.advance(dt);
        if gesture.finished() && !self.next.is_empty() {
            self.play_next(gestures, vfs);
        }
        heard
    }

    /// Le joueur a son corps à lui : aucun paquet, et la dernière séquence est finie.
    pub fn is_free(&self) -> bool {
        self.package == 0 && self.gesture.as_ref().is_none_or(|(_, g)| g.finished())
    }

    /// Attend-il sur une séquence sans fin ?
    pub fn is_waiting(&self) -> bool {
        self.gesture.as_ref().is_some_and(|(_, gesture)| gesture.remaining().is_infinite())
    }

    /// Le paquet qui le tient, et la séquence en cours avec son avancée : de quoi l'enregistrer.
    pub fn state(&self) -> (u32, u32, f32) {
        self.gesture.as_ref().map_or((self.package, 0, 0.0), |(form, g)| (self.package, *form, g.time))
    }

    /// Reprend là où [`Body::state`] l'avait laissé.
    pub fn restore(&mut self, state: (u32, u32, f32), gestures: &Gestures, vfs: &VirtualFileSystem) {
        self.package = state.0;
        self.next = VecDeque::from([state.1]);
        self.play_next(gestures, vfs);
        if let Some((_, gesture)) = &mut self.gesture {
            gesture.time = state.2.clamp(0.0, gesture.duration());
        }
    }

    /// D'où il regarde, à cet instant.
    pub fn view(&self) -> Option<View> {
        let (_, gesture) = self.gesture.as_ref()?;
        let animation = &gesture.clip.animation;
        let local = animation::local_pose(&self.skeleton, animation, animation.start + gesture.time);
        let camera = NifTransform::combine(&self.root, &self.skeleton.to_world(&local)[self.camera]);
        let turn = |v: [f32; 3]| normalize(std::array::from_fn(|r| (0..3).map(|c| camera.rotation[r][c] * v[c]).sum()));
        Some(View { eye: camera.translation, forward: turn(self.axes.0), up: turn(self.axes.1) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::nif::Animation;

    fn gesture(loops: u8) -> Gesture {
        let key = |at: f32, text: &str| (at, text.to_string());
        let clip = Clip {
            animation: Animation { fades: Vec::new(),
                name: String::new(),
                start: 1.0,
                stop: 5.0,
                tracks: Vec::new(),
                text_keys: vec![
                    key(1.0, "start"), key(1.0, "Sound: Debut\r\n"), key(2.0, "StartLoop"),
                    key(2.5, "sound: Boucle"), key(3.0, "EndLoop"), key(4.5, "Sound: Fin"), key(5.0, "end"),
                ],
            },
            pace: 0.0,
            bones: Vec::new(),
            feet: Vec::new(),
        };
        Gesture::new(Arc::new(clip), loops)
    }

    #[test]
    fn a_gesture_loops_the_times_it_is_told_and_names_its_sounds() {
        let mut once = gesture(1);
        let mut heard = Vec::new();
        for _ in 0..60 {
            heard.extend(once.advance(0.1));
        }
        assert!(once.finished());
        assert_eq!(heard, ["Debut", "Boucle", "Boucle", "Fin"]);
    }

    #[test]
    fn an_endless_gesture_stays_in_its_loop_until_released() {
        let mut endless = gesture(255);
        for _ in 0..100 {
            endless.advance(0.13);
        }
        assert!((1.0..2.0).contains(&endless.time) && !endless.finished());
        assert_eq!(endless.remaining(), f32::INFINITY);
        endless.release();
        for _ in 0..40 {
            endless.advance(0.1);
        }
        assert!(endless.finished());
    }

    #[test]
    fn a_view_turns_in_the_frame_of_the_head() {
        let straight = View { eye: [0.0; 3], forward: [0.0, 1.0, 0.0], up: [0.0, 0.0, 1.0] };
        let left = straight.turned(0.5, 0.0);
        assert!((left.yaw() - straight.yaw() - 0.5).abs() < 1e-5);
        let high = straight.turned(0.0, 0.4);
        assert!((high.pitch() - 0.4).abs() < 1e-5 && high.up[2] > 0.9);
        // Tête couchée sur le côté, regarder « à gauche » monte ou descend dans la pièce.
        let lying = View { up: [1.0, 0.0, 0.0], ..straight };
        assert!(lying.turned(0.5, 0.0).pitch().abs() > 0.4);
    }
}
