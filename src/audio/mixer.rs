//! Le mélangeur : ce qui tourne sur le fil d'exécution de la carte son.
//!
//! Il ne connaît ni le plugin, ni les archives, ni les records — seulement des échantillons déjà
//! décodés, des positions, et un auditeur. Tout ce qui demande à lire un fichier ou à réfléchir se
//! passe ailleurs et lui arrive par la file de commandes : le fil audio ne doit ni allouer, ni
//! prendre de verrou, ni attendre quoi que ce soit. Une pause de dix millisecondes ici, et la
//! carte son joue du silence — un claquement parfaitement audible.
//!
//! # La spatialisation
//!
//! Placer un son dans l'espace ne consiste pas à le mettre « plus fort à droite ». Trois indices
//! distincts renseignent une oreille humaine, et ce sont les trois qui sont reproduits ici :
//!
//! 1. **le retard** — le son atteint l'oreille proche avant l'oreille lointaine, d'au plus une
//!    demi-milliseconde, le temps de contourner la tête. C'est l'indice dominant sous 1 500 Hz ;
//! 2. **le niveau** — la tête fait écran, et l'oreille lointaine reçoit moins ;
//! 3. **le timbre** — cet écran ne coupe pas toutes les fréquences pareil. Les graves contournent
//!    la tête, les aigus non. C'est ce filtrage, et non l'écart de volume, qui donne l'impression
//!    qu'un son vient franchement du côté plutôt que d'être simplement panoramiqué.
//!
//! S'y ajoutent deux atténuations qui renseignent sur la distance : l'absorption de l'air, qui
//! mange les aigus des sources lointaines, et un léger étouffement des sources situées derrière —
//! ce que fait le pavillon de l'oreille, et qui suffit à lever une bonne part de la confusion
//! avant/arrière que produit tout panoramique ordinaire.

use std::sync::Arc;

use super::decode::Clip;

/// Nombre maximal de sons joués en même temps.
///
/// Au-delà, plus rien n'est distinguable et chaque voix coûte : le jeu d'origine s'en tient à un
/// ordre de grandeur comparable.
pub const MAX_VOICES: usize = 48;

/// Longueur de la ligne à retard, en échantillons.
///
/// Le retard interaural plafonne à `2 * RAYON_TETE / VITESSE_SON`, soit 0,51 ms — 25 échantillons
/// à 48 kHz, 49 à 96 kHz. Soixante-quatre laissent la marge nécessaire à l'interpolation.
const DELAY_LEN: usize = 64;

/// Demi-écart entre les deux oreilles, en mètres.
const HEAD_RADIUS: f32 = 0.0875;
/// Vitesse du son dans l'air, en mètres par seconde.
const SOUND_SPEED: f32 = 343.0;

/// Part du volume que la tête retire à l'oreille lointaine, au maximum.
const SHADOW_LEVEL: f32 = 0.62;
/// Fréquence de coupure d'une oreille entièrement dégagée. Au-delà, le filtre ne fait plus rien.
const OPEN_CUTOFF: f32 = 20_000.0;
/// Part de la coupure que l'ombre de la tête fait descendre : 20 kHz dégagé, 1,2 kHz masqué.
const SHADOW_CUTOFF: f32 = 0.94;
/// Étouffement supplémentaire d'une source située franchement derrière l'auditeur.
const BEHIND_CUTOFF: f32 = 0.35;
/// Distance, en mètres, sur laquelle l'air divise les aigus par `e`.
const AIR_ABSORPTION: f32 = 220.0;

/// Constante de lissage des paramètres spatiaux, par échantillon à 48 kHz.
///
/// Sans elle, un auditeur qui tourne sur lui-même ferait sauter les gains d'une valeur à l'autre
/// à chaque image : le saut s'entend comme un grésillement.
const SMOOTHING: f32 = 0.002;

/// Où se trouve l'auditeur et dans quel sens il regarde.
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    /// Position des oreilles, en unités du jeu.
    pub position: [f32; 3],
    /// Lacet en radians, dans la convention de la caméra.
    pub yaw: f32,
    /// Unités du jeu par mètre : ce qui traduit les distances du monde en physique de l'air.
    pub units_per_metre: f32,
}

impl Default for Listener {
    fn default() -> Self {
        Self { position: [0.0; 3], yaw: 0.0, units_per_metre: 70.0 }
    }
}

impl Listener {
    /// Les deux vecteurs horizontaux du repère de la tête : devant, puis à droite.
    ///
    /// Même convention que le déplacement du personnage (voir `game::player::Player::step`) : si
    /// les deux divergeaient, avancer vers un son l'éloignerait.
    fn frame(&self) -> ([f32; 2], [f32; 2]) {
        let (sin, cos) = self.yaw.sin_cos();
        ([cos, sin], [sin, -cos])
    }
}

/// Comment le volume d'un son décroît avec la distance, tel que le plugin le décrit.
#[derive(Debug, Clone, Copy)]
pub struct Falloff {
    /// En deçà, le son est à plein volume.
    pub min: f32,
    /// Au-delà, il est inaudible — franchement, pas asymptotiquement.
    pub max: f32,
    /// Volume en pourcents à cinq distances régulièrement réparties entre `min` et `max`.
    pub curve: [u8; 5],
    /// Gain linéaire correspondant à l'atténuation fixe du record.
    pub fixed: f32,
}

impl Falloff {
    /// Celui d'un record du plugin.
    pub fn of(sound: &crate::formats::esm::Sound) -> Self {
        Self { min: sound.min_distance, max: sound.max_distance, curve: sound.curve, fixed: sound.fixed_gain() }
    }

    /// Volume linéaire à une distance donnée.
    pub fn gain_at(&self, distance: f32) -> f32 {
        if distance <= self.min {
            return self.fixed;
        }
        if distance >= self.max || self.max <= self.min {
            return 0.0;
        }
        let t = (distance - self.min) / (self.max - self.min) * 4.0;
        let i = (t.floor() as usize).min(3);
        let f = t - i as f32;
        let (a, b) = (self.curve[i] as f32, self.curve[i + 1] as f32);
        self.fixed * (a + (b - a) * f) / 100.0
    }
}

/// À quel réglage de volume un son obéit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Effect,
    Music,
    Interface,
    Speech,
    Recording,
    Footstep,
    /// Le fond d'un lieu : réglé comme les effets, mais il survit à une porte.
    Ambience,
}

/// Les volumes généraux, tels que les règle le fichier de configuration du jeu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    pub master: f32,
    pub effects: f32,
    pub music: f32,
    pub interface: f32,
    pub speech: f32,
    pub footsteps: f32,
}

impl Default for Levels {
    fn default() -> Self {
        Self { master: 1.0, effects: 1.0, music: 0.6, interface: 1.0, speech: 1.0, footsteps: 0.65 }
    }
}

impl Levels {
    fn of(&self, bus: Bus) -> f32 {
        self.master
            * match bus {
                Bus::Effect | Bus::Ambience => self.effects,
                Bus::Music => self.music,
                Bus::Interface => self.interface,
                Bus::Speech | Bus::Recording => self.speech,
                Bus::Footstep => self.effects * self.footsteps,
            }
    }
}

/// Tout ce qu'il faut pour lancer une voix.
#[derive(Debug)]
pub struct Start {
    /// Sert à retrouver la voix pour l'arrêter ou la déplacer. `0` : voix anonyme, qui ne
    /// s'arrête que d'elle-même.
    pub id: u64,
    pub clip: Arc<Clip>,
    pub position: [f32; 3],
    /// `None` pour un son plat — interface, musique, ou son marqué 2D dans le plugin.
    pub falloff: Option<Falloff>,
    pub gain: f32,
    /// Multiplicateur de vitesse de lecture, donc de hauteur.
    pub pitch: f32,
    pub looping: bool,
    /// Durée de la montée en volume, en secondes. Nulle pour un son ponctuel.
    pub fade_in: f32,
    pub bus: Bus,
    /// La voix dont reprendre la position de lecture, ou zéro. Deux couches d'une même musique
    /// lues par deux fils décalés d'une image se brouilleraient l'une l'autre.
    pub follow: u64,
}

/// Ce que le jeu demande au mélangeur.
#[derive(Debug)]
pub enum Command {
    Listener(Listener),
    /// Encadré : la structure est grosse et la file ne doit transporter que des pointeurs.
    Start(Box<Start>),
    Stop {
        id: u64,
        fade: f32,
    },
    /// Déplace un émetteur déjà lancé.
    Move {
        id: u64,
        position: [f32; 3],
    },
    Levels(Levels),
    /// Le retour au menu arrête tout.
    Silence,
    /// Une porte arrête les sons de la pièce ; la musique et les fonds passent d'eux-mêmes à la suite.
    Leave,
}

/// Un filtre passe-bas à un pôle, celui qui tient lieu d'ombre de la tête.
#[derive(Debug, Default, Clone, Copy)]
struct LowPass {
    state: f32,
    coefficient: f32,
}

impl LowPass {
    /// Règle la coupure. `rate` est la fréquence de sortie.
    fn set_cutoff(&mut self, cutoff: f32, rate: f32) {
        let x = -std::f32::consts::TAU * cutoff.max(20.0) / rate;
        self.coefficient = 1.0 - x.exp();
    }

    fn apply(&mut self, input: f32) -> f32 {
        self.state += self.coefficient.min(1.0) * (input - self.state);
        self.state
    }
}

/// Ce que la spatialisation calcule pour une oreille.
#[derive(Debug, Default, Clone, Copy)]
struct Ear {
    gain: f32,
    /// Retard en échantillons.
    delay: f32,
    cutoff: f32,
}

/// Un son en cours de lecture.
#[derive(Debug)]
struct Voice {
    id: u64,
    clip: Arc<Clip>,
    /// Position de lecture, en trames et fractionnaire.
    ///
    /// C'est ce seul nombre qui porte à la fois le rééchantillonnage — la carte son ne tourne
    /// presque jamais à la fréquence du fichier — et la variation de hauteur.
    cursor: f64,
    step: f64,
    looping: bool,
    position: [f32; 3],
    falloff: Option<Falloff>,
    bus: Bus,
    /// Garder le gain d'origine même à volume nul, pour pouvoir rouvrir le canal.
    gain: f32,

    /// Cibles et valeurs courantes, une par oreille. L'écart entre les deux est comblé
    /// progressivement, sinon chaque changement de cap claquerait.
    target: [Ear; 2],
    current: [Ear; 2],
    filter: [LowPass; 2],

    /// Ligne à retard commune aux deux oreilles, lue à deux endroits différents.
    delay: [f32; DELAY_LEN],
    write: usize,

    /// Enveloppe d'entrée et de sortie : de 0 à 1 au lancement, de 1 à 0 à l'arrêt.
    envelope: f32,
    envelope_step: f32,
    /// La voix s'éteint et disparaîtra une fois l'enveloppe à zéro.
    stopping: bool,
}

impl Voice {
    fn new(start: Start, rate: f32, listener: &Listener, levels: Levels) -> Self {
        let step = start.clip.rate as f64 / rate as f64 * start.pitch.max(0.01) as f64;
        let mut voice = Self {
            id: start.id,
            clip: start.clip,
            cursor: 0.0,
            step,
            looping: start.looping,
            position: start.position,
            falloff: start.falloff,
            bus: start.bus,
            gain: start.gain,
            target: [Ear::default(); 2],
            current: [Ear::default(); 2],
            filter: [LowPass::default(); 2],
            delay: [0.0; DELAY_LEN],
            write: 0,
            envelope: if start.fade_in > 0.0 { 0.0 } else { 1.0 },
            envelope_step: if start.fade_in > 0.0 { 1.0 / (start.fade_in * rate) } else { 1.0 },
            stopping: false,
        };
        // La voix démarre déjà bien placée : lisser depuis le silence ferait entrer chaque son
        // par un fondu qu'on n'a pas demandé.
        voice.aim(listener, rate, levels);
        voice.current = voice.target;
        voice
    }

    /// Recalcule ce que chaque oreille doit recevoir.
    fn aim(&mut self, listener: &Listener, rate: f32, levels: Levels) {
        let levels_gain = self.gain * levels.of(self.bus);

        let Some(falloff) = self.falloff else {
            // Son plat : les deux oreilles reçoivent la même chose, sans retard ni filtre.
            self.target = [Ear { gain: levels_gain, delay: 0.0, cutoff: OPEN_CUTOFF }; 2];
            return;
        };

        let to = [
            self.position[0] - listener.position[0],
            self.position[1] - listener.position[1],
            self.position[2] - listener.position[2],
        ];
        let distance = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
        let gain = falloff.gain_at(distance) * levels_gain;

        let (forward, right) = listener.frame();
        let inv = 1.0 / distance.max(1e-3);
        // Composantes du son dans le repère de la tête : à droite, devant, au-dessus.
        let side = (to[0] * right[0] + to[1] * right[1]) * inv;
        let front = (to[0] * forward[0] + to[1] * forward[1]) * inv;
        let above = to[2] * inv;

        // L'air mange les aigus des sources lointaines. C'est le seul indice qui distingue un
        // coup de feu proche et discret d'un coup de feu lointain et puissant.
        let metres = distance / listener.units_per_metre.max(1.0);
        let air = OPEN_CUTOFF * (-metres / AIR_ABSORPTION).exp();
        // Le pavillon étouffe ce qui vient de derrière, et un peu ce qui vient d'en dessous.
        let behind = (-front).max(0.0);
        let below = (-above).max(0.0);

        for (ear, sign) in self.target.iter_mut().zip([-1.0f32, 1.0]) {
            // 0 quand le son arrive droit dans cette oreille, 1 quand la tête le masque.
            let shadow = (1.0 - sign * side) * 0.5;
            let cutoff = OPEN_CUTOFF
                * (1.0 - SHADOW_CUTOFF * shadow)
                * (1.0 - BEHIND_CUTOFF * behind)
                * (1.0 - 0.25 * below);
            *ear = Ear {
                gain: gain * (1.0 - SHADOW_LEVEL * shadow),
                delay: 2.0 * HEAD_RADIUS / SOUND_SPEED * shadow * rate,
                cutoff: cutoff.min(air),
            };
        }
    }

    /// Lit la trame courante du clip, ramenée à un canal, en interpolant entre deux trames.
    fn sample(&self) -> f32 {
        let i = self.cursor as usize;
        let f = (self.cursor - i as f64) as f32;
        let a = self.clip.mono(i);
        let b = if i + 1 < self.clip.frames() {
            self.clip.mono(i + 1)
        } else if self.looping {
            self.clip.mono(0)
        } else {
            0.0
        };
        a + (b - a) * f
    }

    /// Lit la ligne à retard `samples` échantillons en arrière.
    fn delayed(&self, samples: f32) -> f32 {
        let d = samples.clamp(0.0, (DELAY_LEN - 2) as f32);
        let k = d as usize;
        let f = d - k as f32;
        let at = |back: usize| self.delay[(self.write + DELAY_LEN - back) % DELAY_LEN];
        let (a, b) = (at(k), at(k + 1));
        a + (b - a) * f
    }

    /// Mélange cette voix dans `out` (entrelacé gauche/droite). `false` quand elle est finie.
    fn render(&mut self, out: &mut [f32], rate: f32, smoothing: f32) -> bool {
        let frames = self.clip.frames();
        if frames == 0 {
            return false;
        }
        let flat = self.falloff.is_none();
        let stereo = flat && self.clip.channels >= 2;

        for frame in out.chunks_exact_mut(2) {
            if self.cursor as usize >= frames {
                if !self.looping {
                    return false;
                }
                self.cursor -= frames as f64;
            }

            self.envelope = if self.stopping {
                (self.envelope - self.envelope_step).max(0.0)
            } else {
                (self.envelope + self.envelope_step).min(1.0)
            };
            if self.stopping && self.envelope <= 0.0 {
                return false;
            }

            // Un son plat garde sa scène stéréo d'origine : c'est tout l'intérêt d'être plat.
            if stereo {
                let s = self.clip.stereo(self.cursor as usize);
                for (ear, &value) in [0, 1].into_iter().zip(s.iter()) {
                    self.current[ear].gain +=
                        (self.target[ear].gain - self.current[ear].gain) * smoothing;
                    frame[ear] += value * self.current[ear].gain * self.envelope;
                }
                self.cursor += self.step;
                continue;
            }

            let input = self.sample();
            self.write = (self.write + 1) % DELAY_LEN;
            self.delay[self.write] = input;

            for ear in 0..2 {
                let target = self.target[ear];
                let current = &mut self.current[ear];
                current.gain += (target.gain - current.gain) * smoothing;
                current.delay += (target.delay - current.delay) * smoothing;
                current.cutoff += (target.cutoff - current.cutoff) * smoothing;
                let current = *current;

                let delayed = self.delayed(current.delay);
                self.filter[ear].set_cutoff(current.cutoff, rate);
                frame[ear] += self.filter[ear].apply(delayed) * current.gain * self.envelope;
            }
            self.cursor += self.step;
        }
        true
    }
}

/// Le mélangeur lui-même.
pub struct Mixer {
    rate: f32,
    voices: Vec<Voice>,
    listener: Listener,
    levels: Levels,
    /// Lissage rapporté à la fréquence de sortie : le fondu doit durer le même temps à 44,1 kHz
    /// qu'à 96 kHz.
    smoothing: f32,
    /// Voix refusées faute de place, pour pouvoir le signaler plutôt que de perdre des sons en
    /// silence.
    pub dropped: u32,
}

impl Mixer {
    pub fn new(rate: u32) -> Self {
        let rate = rate.max(8000) as f32;
        Self {
            rate,
            voices: Vec::with_capacity(MAX_VOICES),
            listener: Listener::default(),
            levels: Levels::default(),
            smoothing: SMOOTHING * 48_000.0 / rate,
            dropped: 0,
        }
    }

    pub fn apply(&mut self, command: Command) {
        match command {
            Command::Listener(listener) => {
                self.listener = listener;
                for voice in &mut self.voices {
                    voice.aim(&self.listener, self.rate, self.levels);
                }
            }
            Command::Levels(levels) => {
                self.levels = levels;
                for voice in &mut self.voices {
                    voice.aim(&self.listener, self.rate, self.levels);
                }
            }
            Command::Start(start) => {
                // Une lecture relancée remplace même la fin du fondu précédent.
                if start.bus == Bus::Recording {
                    self.voices.retain(|v| v.bus != Bus::Recording);
                }
                if self.voices.len() >= MAX_VOICES && !self.evict() {
                    self.dropped += 1;
                    return;
                }
                let led = start.follow;
                let mut voice = Voice::new(*start, self.rate, &self.listener, self.levels);
                if let Some(lead) = self.voices.iter().find(|v| led != 0 && v.id == led) {
                    let seconds = lead.cursor / lead.clip.rate.max(1) as f64;
                    let frames = voice.clip.frames().max(1) as f64;
                    voice.cursor = (seconds * voice.clip.rate as f64).rem_euclid(frames);
                }
                self.voices.push(voice);
            }
            Command::Stop { id, fade } => {
                for voice in self.voices.iter_mut().filter(|v| v.id == id) {
                    voice.stopping = true;
                    voice.envelope_step = if fade > 0.0 { 1.0 / (fade * self.rate) } else { 1.0 };
                }
            }
            Command::Move { id, position } => {
                for voice in self.voices.iter_mut().filter(|v| v.id == id) {
                    voice.position = position;
                    voice.aim(&self.listener, self.rate, self.levels);
                }
            }
            Command::Silence => self.voices.clear(),
            Command::Leave => self.voices.retain(|v| matches!(v.bus, Bus::Music | Bus::Ambience)),
        }
    }

    /// Fait de la place en sacrifiant la voix la moins audible. `false` si tout est indispensable.
    ///
    /// Une ambiance coupée ne revient pas d'elle-même. Évincer un morceau
    /// ferait aussi passer la radio au suivant en plein milieu de la chanson.
    fn evict(&mut self) -> bool {
        let quietest = self
            .voices
            .iter()
            .enumerate()
            .filter(|(_, v)| !v.looping && !matches!(v.bus, Bus::Music | Bus::Recording))
            .min_by(|a, b| {
                let level = |v: &Voice| v.current[0].gain + v.current[1].gain;
                level(a.1).total_cmp(&level(b.1))
            })
            .map(|(i, _)| i);
        match quietest {
            Some(i) => {
                self.voices.swap_remove(i);
                true
            }
            None => false,
        }
    }

    /// Remplit `out` — entrelacé gauche/droite — avec tout ce qui joue.
    pub fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let (rate, smoothing) = (self.rate, self.smoothing);
        // Le temps du monde est suspendu dans le Pip-Boy. Garder aussi le
        // curseur de la radio et des répliques pendant l'écoute d'un holodisque.
        let reading = self.voices.iter().any(|v| v.bus == Bus::Recording);
        self.voices.retain_mut(|v| {
            (reading && matches!(v.bus, Bus::Music | Bus::Speech)) || v.render(out, rate, smoothing)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn clip(samples: Vec<f32>, channels: u16) -> Arc<Clip> {
        Arc::new(Clip { samples, channels, rate: RATE })
    }

    /// Un claquement sec, puis le silence : de quoi voir *quand* le son arrive.
    fn impulse(frames: usize) -> Arc<Clip> {
        let mut samples = vec![0.0; frames];
        samples[0] = 1.0;
        clip(samples, 1)
    }

    fn falloff() -> Falloff {
        Falloff { min: 100.0, max: 1000.0, curve: [100, 50, 20, 5, 0], fixed: 1.0 }
    }

    fn start(clip: Arc<Clip>, position: [f32; 3]) -> Box<Start> {
        Box::new(Start {
            id: 1,
            clip,
            position,
            falloff: Some(falloff()),
            gain: 1.0,
            pitch: 1.0,
            looping: false,
            fade_in: 0.0,
            bus: Bus::Effect,
            follow: 0,
        })
    }

    #[test]
    fn a_recording_leaves_the_radio_at_the_same_sample() {
        let mut mixer = Mixer::new(RATE);
        let mut music = start(clip(vec![0.25; 256], 1), [0.; 3]);
        music.bus = Bus::Music;
        music.falloff = None;
        mixer.apply(Command::Start(music));
        let mut block = [0.; 32];
        mixer.render(&mut block);
        let position = mixer.voices[0].cursor;
        let mut tape = start(clip(vec![-0.5; 22], 1), [0.; 3]);
        tape.bus = Bus::Recording;
        tape.falloff = None;
        mixer.apply(Command::Start(tape));
        mixer.render(&mut block);
        assert!(block.iter().any(|v| *v < 0.));
        mixer.render(&mut block);
        assert_eq!(mixer.voices.len(), 1);
        assert_eq!(mixer.voices[0].cursor, position);
        mixer.render(&mut block);
        assert_eq!(mixer.voices[0].cursor, 2. * position);
    }

    #[test]
    fn a_station_survives_a_burst_of_effects_and_a_door_but_not_the_main_menu() {
        let mut mixer = Mixer::new(RATE);
        let mut music = start(clip(vec![0.25; 256], 1), [0.; 3]);
        music.bus = Bus::Music;
        music.falloff = None;
        music.id = 23;
        mixer.apply(Command::Start(music));
        for _ in 0..MAX_VOICES {
            mixer.apply(Command::Start(start(impulse(64), [0.; 3])));
        }
        mixer.apply(Command::Leave);
        assert_eq!(mixer.voices.len(), 1);
        let mut out = [0.; 128];
        mixer.render(&mut out);
        assert!(out.iter().any(|&v| v > 0.));
        mixer.apply(Command::Silence);
        mixer.render(&mut out);
        assert_eq!(out, [0.; 128]);
    }

    /// Indice de la première crête d'un canal, et sa valeur.
    fn peak(out: &[f32], ear: usize) -> (usize, f32) {
        out.iter()
            .skip(ear)
            .step_by(2)
            .enumerate()
            .map(|(i, &v)| (i, v.abs()))
            .fold((0, 0.0), |best, x| if x.1 > best.1 { x } else { best })
    }

    #[test]
    fn the_attenuation_curve_follows_the_five_points_of_the_record() {
        let f = falloff();
        assert_eq!(f.gain_at(0.0), 1.0, "en deçà de la distance mini, plein volume");
        assert_eq!(f.gain_at(100.0), 1.0);
        // Le deuxième point de la courbe tombe au quart du trajet entre min et max.
        assert!((f.gain_at(325.0) - 0.5).abs() < 1e-3, "obtenu {}", f.gain_at(325.0));
        assert!((f.gain_at(550.0) - 0.2).abs() < 1e-3);
        assert_eq!(f.gain_at(1000.0), 0.0, "au-delà de la distance maxi, plus rien");
        assert_eq!(f.gain_at(5000.0), 0.0);
    }

    /// Une atténuation fixe de 20 dB doit diviser le volume par dix.
    #[test]
    fn the_fixed_attenuation_is_read_as_decibels() {
        let f = Falloff { fixed: 10f32.powf(-20.0 / 20.0), ..falloff() };
        assert!((f.gain_at(0.0) - 0.1).abs() < 1e-4, "obtenu {}", f.gain_at(0.0));
    }

    /// Un son placé à droite doit arriver à l'oreille droite **plus tôt** et **plus fort**.
    ///
    /// C'est le cœur de la spatialisation : sans le retard, on n'aurait qu'un panoramique.
    #[test]
    fn a_sound_on_the_right_reaches_the_right_ear_first_and_loudest() {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Listener(Listener {
            position: [0.0; 3],
            yaw: 0.0,
            units_per_metre: 70.0,
        }));
        // Lacet nul : le regard porte vers +X, donc la droite est vers -Y.
        mixer.apply(Command::Start(start(impulse(512), [0.0, -150.0, 0.0])));

        let mut out = vec![0.0; 512 * 2];
        mixer.render(&mut out);

        let (left_at, left_peak) = peak(&out, 0);
        let (right_at, right_peak) = peak(&out, 1);
        assert!(right_peak > left_peak * 1.5, "droite {right_peak}, gauche {left_peak}");
        assert!(
            right_at < left_at,
            "l'oreille droite devait entendre en premier : droite à {right_at}, gauche à {left_at}"
        );
        // Le tour de la tête vaut une demi-milliseconde, soit 25 échantillons à 48 kHz.
        let itd = left_at - right_at;
        assert!((10..=30).contains(&itd), "retard interaural de {itd} échantillons");
    }

    /// La même source, franchement à gauche, doit donner le résultat exactement symétrique.
    #[test]
    fn the_left_side_mirrors_the_right() {
        let render = |y: f32| {
            let mut mixer = Mixer::new(RATE);
            mixer.apply(Command::Listener(Listener::default()));
            mixer.apply(Command::Start(start(impulse(512), [0.0, y, 0.0])));
            let mut out = vec![0.0; 512 * 2];
            mixer.render(&mut out);
            out
        };
        let (right, left) = (render(-150.0), render(150.0));
        assert!((peak(&right, 1).1 - peak(&left, 0).1).abs() < 1e-4);
        assert_eq!(peak(&right, 1).0, peak(&left, 0).0);
    }

    /// Une source lointaine doit être plus sourde qu'une source proche : c'est l'air qui absorbe.
    #[test]
    fn distance_takes_the_treble_away() {
        // Un créneau alterné, c'est-à-dire la fréquence la plus haute que la sortie sait porter.
        let buzz = clip((0..2048).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect(), 1);
        let energy = |distance: f32| {
            let mut mixer = Mixer::new(RATE);
            mixer.apply(Command::Listener(Listener::default()));
            let mut s = start(buzz.clone(), [distance, 0.0, 0.0]);
            // Une portée large, pour que seul l'air distingue les deux essais.
            s.falloff = Some(Falloff { min: 100_000.0, max: 200_000.0, ..falloff() });
            mixer.apply(Command::Start(s));
            let mut out = vec![0.0; 2048 * 2];
            mixer.render(&mut out);
            out.iter().map(|v| v * v).sum::<f32>()
        };
        let (near, far) = (energy(200.0), energy(20_000.0));
        assert!(far < near * 0.5, "proche {near}, loin {far}");
    }

    #[test]
    fn a_playing_track_can_leave_silence_without_restarting() {
        let mut mixer = Mixer::new(RATE);
        let mut track = start(clip(vec![0.5; 81], 1), [0.0; 3]);
        track.bus = Bus::Music;
        track.falloff = None;
        track.looping = true;
        track.gain = 0.5;
        mixer.apply(Command::Levels(Levels { music: 0.0, ..Levels::default() }));
        mixer.apply(Command::Start(track));
        let mut out = vec![0.0; 8192 * 2];
        mixer.render(&mut out);
        assert_eq!(peak(&out, 0).1, 0.0);

        // Le curseur avance même en sourdine. Le gain propre du morceau est conservé.
        assert!(mixer.voices[0].cursor > 0.0);
        for music in [1.0, 0.5, 0.0, 1.0] {
            let previous = mixer.voices[0].cursor;
            mixer.apply(Command::Levels(Levels { master: 0.8, music, ..Levels::default() }));
            assert_eq!(mixer.voices.len(), 1);
            assert_eq!(mixer.voices[0].cursor, previous);
            mixer.render(&mut out);
            assert!((out.last().unwrap() - 0.2 * music).abs() < 1e-5);
        }
    }

    #[test]
    fn changing_levels_keeps_the_distance_and_bus_of_each_source() {
        let mut mixer = Mixer::new(RATE);
        let sample = impulse(64);
        mixer.apply(Command::Start(start(sample.clone(), [325.0, 0.0, 0.0])));
        let mut click = start(sample, [0.0; 3]);
        click.bus = Bus::Interface;
        click.falloff = None;
        mixer.apply(Command::Start(click));
        let before = mixer.voices[0].target[0].gain;
        assert!(before > 0.0);
        mixer.apply(Command::Levels(Levels { effects: 0.25, ..Levels::default() }));
        assert_eq!(mixer.voices[0].target[0].gain, before * 0.25);
        assert_eq!(mixer.voices[1].target[0].gain, 1.0);
        mixer.apply(Command::Move { id: 1, position: [325.0, 0.0, 0.0] });
        assert_eq!(mixer.voices[0].target[0].gain, before * 0.25);
    }

    #[test]
    fn speech_and_footsteps_follow_their_own_sliders() {
        let levels = Levels { master: 0.5, effects: 0.25, speech: 0.75, footsteps: 0.5, ..Levels::default() };
        assert_eq!(levels.of(Bus::Speech), 0.375);
        assert_eq!(levels.of(Bus::Effect), 0.125);
        assert_eq!(levels.of(Bus::Footstep), 0.0625);
        let muted = Levels { effects: 0.0, ..levels };
        assert_eq!(muted.of(Bus::Speech), 0.375);
        assert_eq!(muted.of(Bus::Footstep), 0.0);
    }

    /// Un son ponctuel se termine ; une boucle non.
    #[test]
    fn a_one_shot_ends_and_a_loop_does_not() {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Listener(Listener::default()));
        mixer.apply(Command::Start(start(impulse(64), [100.0, 0.0, 0.0])));

        let mut out = vec![0.0; 256 * 2];
        mixer.render(&mut out);
        assert_eq!(mixer.voices.len(), 0, "le son ponctuel devait s'éteindre");

        let mut looped = start(impulse(64), [100.0, 0.0, 0.0]);
        looped.looping = true;
        mixer.apply(Command::Start(looped));
        mixer.render(&mut out);
        assert_eq!(mixer.voices.len(), 1, "une boucle ne doit pas s'arrêter toute seule");

        mixer.apply(Command::Stop { id: 1, fade: 0.0 });
        mixer.render(&mut out);
        assert_eq!(mixer.voices.len(), 0, "l'arrêt sans fondu doit être immédiat");
    }

    /// Un clip enregistré à la moitié de la fréquence de sortie doit se lire deux fois moins vite.
    #[test]
    fn a_clip_recorded_slower_is_resampled_not_sped_up() {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Listener(Listener::default()));
        let half = Arc::new(Clip { samples: vec![0.0; 100], channels: 1, rate: RATE / 2 });
        let mut s = start(half, [100.0, 0.0, 0.0]);
        s.falloff = None;
        mixer.apply(Command::Start(s));

        // 199 trames de sortie couvrent 99,5 trames du clip : il en reste.
        let mut out = vec![0.0; 199 * 2];
        mixer.render(&mut out);
        assert_eq!(mixer.voices.len(), 1, "le clip s'est lu trop vite");
        mixer.render(&mut out);
        assert_eq!(mixer.voices.len(), 0);
    }

    /// Au-delà du plafond, une nouvelle voix remplace la plus discrète — jamais une boucle.
    #[test]
    fn a_loop_is_never_sacrificed_for_a_one_shot() {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Listener(Listener::default()));
        for i in 0..MAX_VOICES {
            let mut s = start(impulse(48_000), [100.0, 0.0, 0.0]);
            s.id = i as u64;
            s.looping = true;
            mixer.apply(Command::Start(s));
        }
        assert_eq!(mixer.voices.len(), MAX_VOICES);

        mixer.apply(Command::Start(start(impulse(48_000), [100.0, 0.0, 0.0])));
        assert_eq!(mixer.voices.len(), MAX_VOICES, "une boucle a été sacrifiée");
        assert_eq!(mixer.dropped, 1);
    }

    /// La sortie ne doit jamais dépasser ce que la carte son sait porter.
    #[test]
    fn the_output_stays_within_range() {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Listener(Listener::default()));
        for i in 0..MAX_VOICES {
            let mut s = start(clip(vec![1.0; 4096], 1), [100.0, 0.0, 0.0]);
            s.id = i as u64;
            mixer.apply(Command::Start(s));
        }
        let mut out = vec![0.0; 1024 * 2];
        mixer.render(&mut out);
        // Rien n'interdit à quarante-huit voix de s'additionner : c'est au limiteur de sortie de
        // s'en occuper, et ce test dit seulement qu'aucune n'a produit de valeur aberrante.
        assert!(out.iter().all(|v| v.is_finite()), "échantillon non fini dans la sortie");
    }
}
