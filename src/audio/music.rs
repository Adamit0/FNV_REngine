//! La musique : quoi jouer, quand, et comment passer de l'un à l'autre.
//!
//! Par ordre de priorité : le morceau qu'un script ou le menu impose, le combat, le lieu, puis les
//! phrases brèves du désert. Tout vient du plugin (voir [`crate::formats::esm::soundscape`]) :
//!
//! * un **lieu** a jusqu'à trois couches, du bord au cœur, de jour et de nuit. Les trois durent la
//!   même chose à l'échantillon près (132,6 s pour Goodsprings) : ce sont les pupitres d'un même
//!   morceau, et passer de l'un à l'autre garde la position de lecture ;
//! * un **souterrain** a trois couches aussi : exploration, menace, combat ;
//! * un **combat** commence par une ponctuation, tourne en boucle, et finit par une autre ;
//! * le **désert** n'a pas de musique continue : une phrase toutes les 4 à 16 minutes de jour, 6 à 12
//!   la nuit, prise parmi 254. Le silence y est voulu.

use std::collections::HashMap;
use std::sync::mpsc::Sender;

use crate::formats::esm::MusicTrack;
use crate::formats::esm::soundscape::{Controller, MediaSet, Region, SetKind};

use super::bank::Rng;
use super::desk::{Desk, Moment, Play, Stings, Tension};
use super::loader::Fetch;
use super::mixer::{Bus, Command};

/// Fondu du thème et des morceaux imposés.
const FADE: f32 = 4.0;
/// Fondu d'un lieu qu'on quitte ou qu'on aborde (`fRegionLoopFadeOutTime` et `InTime`).
const LEAVE: f32 = 5.0;
/// Celui d'une porte franchie : l'oreille change de lieu d'un coup.
const DOOR: f32 = 1.5;
/// Le combat est fini quand plus personne n'en veut au joueur depuis ce temps, à défaut du plugin.
const CALM: f32 = 3.0;
/// La région qui sert de repli : 15 543 cellules de la Mojave s'en remettent à elle.
const DESERT: &str = "AudioExtDesertDefault";

/// Le morceau en cours.
#[derive(Debug, Clone, Default)]
struct Deck {
    file: String,
    voice: u64,
    length: f32,
    /// Secondes écoulées depuis le début du morceau, puis depuis que cette couche joue.
    at: f32,
    held: f32,
    looping: bool,
}

/// Ce qu'on veut entendre.
#[derive(Debug, Clone, PartialEq)]
struct Cue {
    file: String,
    gain: f32,
    looping: bool,
    /// Durée du passage depuis le morceau précédent.
    fade: f32,
    /// Même œuvre que ce qui joue : reprendre à la même position.
    sync: bool,
    /// Recouvrement de la fin par le début suivant, zéro pour ne pas recommencer.
    overlap: f32,
}

#[derive(Debug, Clone, Default)]
struct Forced {
    cue: Option<Cue>,
    /// Le lieu où un script l'a lancé, ou zéro pour le menu : le quitter y met fin.
    place: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Fight {
    #[default]
    None,
    /// Une seconde de latence : un regard hostile aussitôt perdu ne déclenche rien.
    Waiting(f32),
    /// Depuis combien de temps tout est calme.
    On(f32),
    /// Reprendre son souffle avant que le lieu se fasse réentendre.
    Recovering(f32),
}

/// Le chef d'orchestre.
pub struct Conductor {
    catalogue: HashMap<u32, MusicTrack>,
    deck: Option<Deck>,
    forced: Forced,
    fight: Fight,
    battle: u32,
    /// Le repère qui commande, le contrôleur dont vient le jeu en cours, et ce jeu.
    marker: u32,
    controller: u32,
    set: u32,
    place: u32,
    /// Une porte vient d'être franchie : le prochain passage est bref.
    door: bool,
    stings: Stings,
    /// Secondes avant la prochaine phrase, et la région qui l'a promise.
    phrase: Option<(u32, f32)>,
    rng: Rng,
    /// Ce qui joue et pourquoi, pour la console.
    why: String,
}

impl Default for Conductor {
    fn default() -> Self {
        Self {
            catalogue: HashMap::new(),
            deck: None,
            forced: Forced::default(),
            fight: Fight::None,
            battle: 0,
            marker: 0,
            controller: 0,
            set: 0,
            place: 0,
            door: false,
            stings: Stings::default(),
            phrase: None,
            rng: Rng::new(0x4D55_5349),
            why: String::new(),
        }
    }
}

/// `Music\` devant, en minuscules.
fn track(file: &str) -> String {
    format!("music\\{}", file.to_lowercase().replace('/', "\\"))
}

impl Conductor {
    pub fn set_catalogue(&mut self, tracks: &HashMap<u32, MusicTrack>) {
        self.catalogue = tracks.clone();
    }

    /// Change la suite des tirages, pour que deux parties ne commencent pas pareil.
    pub fn shuffle(&mut self, seed: u64) {
        self.rng = Rng::new(seed);
    }

    /// Tout oublier : le mélangeur s'est déjà tu.
    pub fn reset(&mut self) {
        let catalogue = std::mem::take(&mut self.catalogue);
        let rng = std::mem::replace(&mut self.rng, Rng::new(0));
        *self = Self { catalogue, rng, ..Self::default() };
    }

    /// Laisse la place à la radio.
    pub fn interrupt(&mut self, commands: &Sender<Command>) {
        for id in self.deck.take().map(|deck| deck.voice).into_iter().chain(self.stings.voices()) {
            let _ = commands.send(Command::Stop { id, fade: 0.25 });
        }
        self.reset();
    }

    /// Le thème du menu principal : contrairement au reste, aucun record ne le nomme.
    pub fn play_title(&mut self, path: &str) {
        let cue = Cue { file: path.to_lowercase(), gain: 1.0, looping: true, fade: FADE, sync: false, overlap: 0.0 };
        self.forced = Forced { cue: Some(cue), place: 0 };
    }

    /// `PlayMusic` : un morceau du plugin prend le pas sur le lieu et le combat. Un record sans
    /// fichier (`1NoMusic`) y met fin.
    ///
    /// Le signe de `ANAM` dit s'il tourne en boucle, sa valeur de combien le baisser.
    pub fn play_script(&mut self, form: u32) {
        let place = self.place;
        let cue = self.catalogue.get(&form).map(|music| Cue {
            file: track(&music.file),
            gain: 10f32.powf(-music.decibels.abs() / 20.0),
            looping: music.decibels > 0.0,
            fade: 1.0,
            sync: false,
            overlap: 0.0,
        });
        self.forced = Forced { cue, place };
    }

    /// Un fichier sans record, joué une fois : la mort du joueur.
    pub fn play_once(&mut self, path: &str) {
        let cue = Cue { file: path.to_lowercase(), gain: 1.0, looping: false, fade: 0.5, sync: false, overlap: 0.0 };
        self.forced = Forced { cue: Some(cue), place: self.place };
    }

    /// Un combat s'entend : ceux des autres le prolongent alors de plus loin.
    pub fn fighting(&self) -> bool {
        matches!(self.fight, Fight::On(_))
    }

    pub fn update(&mut self, desk: &mut Desk, moment: Option<&Moment>, dt: f32) {
        self.stings.update(desk, dt);
        if let Some(deck) = self.deck.as_mut() {
            deck.at += dt;
            deck.held += dt;
            // Un morceau joué une fois s'achève de lui-même dans le mélangeur.
            if !deck.looping && deck.at >= deck.length {
                if self.forced.cue.as_ref().is_some_and(|cue| cue.file == deck.file) {
                    self.forced.cue = None;
                }
                self.deck = None;
            }
        }
        if let Some(moment) = moment
            && moment.place != self.place
        {
            if self.forced.place != moment.place {
                self.forced.cue = None;
            }
            (self.place, self.marker, self.door) = (moment.place, 0, self.place != 0);
        }

        let (cue, why) = match (self.forced.cue.clone(), moment) {
            (Some(cue), _) => (Some(cue), "morceau imposé".to_string()),
            (None, Some(moment)) => self.choose(desk, moment, dt),
            (None, None) => (None, String::new()),
        };
        self.follow(desk, cue);
        if why != self.why {
            if !why.is_empty() {
                println!("[Musique] {why}");
            }
            self.why = why;
        }
    }

    /// Ce que le plugin prévoit ici et maintenant, et la raison.
    fn choose(&mut self, desk: &mut Desk, moment: &Moment, dt: f32) -> (Option<Cue>, String) {
        let scape = &moment.esm.soundscape;
        let (marker, distance) = match scape.marker_at(moment.place, moment.position, self.marker) {
            Some((marker, distance)) => (Some(marker), distance),
            None => (None, 1.0),
        };
        self.marker = marker.map_or(0, |marker| marker.form);
        let form = marker.map_or(0, |marker| marker.controller);
        let controller = scape.controllers.get(&form);
        let region = scape
            .acoustics_at(moment.place, moment.indoors, moment.position)
            .and_then(|space| scape.regions.get(&space.region));

        // Le jeu du lieu, gardé tant qu'il reste au programme.
        let program = controller.map_or(&[][..], |c| program(c, moment.regard));
        if form != self.controller || !program.contains(&self.set) {
            (self.controller, self.set) = (form, self.draw(program));
        }

        if let Some(cue) = self.battle(desk, moment, controller, region, dt) {
            let set = scape.sets.get(&self.battle);
            return (cue, format!("combat : {}", set.map_or("fin", |s| &s.editor_id)));
        }

        let Some(controller) = controller else {
            self.phrases(desk, moment, region, dt);
            let name = region.map_or("aucune région", |r| &r.editor_id);
            return (None, format!("pas de repère ici ; phrases de passage de {name}"));
        };
        self.hush_phrases(desk);

        // Arrivé au bout, un lieu qui a plusieurs jeux passe au suivant.
        let crossing = scape.sets.get(&self.set).map_or(0.0, |set| set.times[1]);
        if program.len() > 1 && self.deck.as_ref().is_some_and(|d| !d.looping && d.at + crossing >= d.length) {
            self.set = self.draw(program);
        }
        let Some(set) = scape.sets.get(&self.set) else {
            return (None, format!("silence voulu par {}", controller.editor_id));
        };
        let night = !(controller.day..controller.night).contains(&moment.hour);
        let layer = match set.kind {
            SetKind::Dungeon if moment.tension != Tension::Calm && !set.files[2].is_empty() => Some(2),
            SetKind::Dungeon => [1, 2].into_iter().find(|&i| !set.files[i].is_empty()),
            _ => set.layer(distance, night),
        };
        let Some(layer) = layer else { return (None, format!("{} : aucune couche", set.editor_id)) };
        (self.layer(set, layer), format!("lieu {} : {}, couche {}", controller.editor_id, set.editor_id, layer + 1))
    }

    /// La couche d'un jeu, enchaînée à la même position si une autre de ses couches joue.
    fn layer(&self, set: &MediaSet, layer: usize) -> Option<Cue> {
        // Le combat n'attend pas.
        let least = if set.kind == SetKind::Dungeon && layer == 0 { 0.0 } else { set.times[0] };
        let cue = |layer: usize, sync: bool, fade: f32| Cue {
            file: track(&set.files[layer]),
            gain: set.gain(layer),
            looping: false,
            fade,
            sync,
            overlap: set.times[1].max(1.0),
        };
        let sibling = self.deck.as_ref().and_then(|deck| {
            Some((deck, set.files.iter().position(|file| !file.is_empty() && track(file) == deck.file)?))
        });
        Some(match sibling {
            // Une couche tient au moins `DNAM` secondes : marcher sur la limite ne la fait pas battre.
            Some((deck, playing)) if playing != layer && deck.held < least => cue(playing, true, set.times[2]),
            // Le jour et la nuit sont deux morceaux, de 132,6 et 128,5 s à Goodsprings.
            Some((_, playing)) => {
                let same = set.kind == SetKind::Dungeon || (playing < 3) == (layer < 3);
                cue(layer, same, set.times[2].max(0.5))
            }
            None => cue(layer, false, LEAVE),
        })
    }

    /// Fait avancer le combat. `None` quand le lieu a la parole.
    #[allow(clippy::option_option)]
    fn battle(
        &mut self,
        desk: &mut Desk,
        moment: &Moment,
        controller: Option<&Controller>,
        region: Option<&Region>,
        dt: f32,
    ) -> Option<Option<Cue>> {
        let scape = &moment.esm.soundscape;
        let danger = moment.tension == Tension::Battle;
        let set = scape.sets.get(&self.battle);
        let dungeon = set.is_some_and(|set| set.kind == SetKind::Dungeon);
        let time = |i: usize| set.filter(|_| !dungeon).map_or(0.0, |set| set.times[i]);
        self.fight = match self.fight {
            Fight::None if danger => {
                self.battle = self.pick_battle(moment, controller, region);
                match scape.sets.contains_key(&self.battle) {
                    true => Fight::Waiting(0.0),
                    false => Fight::None,
                }
            }
            Fight::None => Fight::None,
            Fight::Waiting(_) if !danger => Fight::None,
            Fight::Waiting(since) if since + dt >= time(0) => {
                self.punctuate(desk, set.map_or(0, |set| set.intro));
                Fight::On(0.0)
            }
            Fight::Waiting(since) => Fight::Waiting(since + dt),
            Fight::On(_) if danger => Fight::On(0.0),
            Fight::On(calm) if calm + dt < moment.esm.setting("fCombatMusicStopTime", CALM) => Fight::On(calm + dt),
            Fight::On(_) => {
                self.punctuate(desk, set.map_or(0, |set| set.outro));
                Fight::Recovering(0.0)
            }
            // Le combat repart avant que le calme soit revenu : sans nouvelle entrée en matière.
            Fight::Recovering(_) if danger => {
                self.battle = self.pick_battle(moment, controller, region);
                Fight::On(0.0)
            }
            Fight::Recovering(since) if since + dt >= time(2) => Fight::None,
            Fight::Recovering(since) => Fight::Recovering(since + dt),
        };
        let set = scape.sets.get(&self.battle)?;
        match self.fight {
            Fight::None | Fight::Waiting(_) => None,
            // Un souterrain retombe sur ses autres couches sans un silence.
            Fight::Recovering(_) if set.kind == SetKind::Dungeon => None,
            Fight::Recovering(_) => Some(None),
            Fight::On(_) => {
                self.phrase = None;
                if set.kind == SetKind::Dungeon {
                    return Some(self.layer(set, 0));
                }
                Some(Some(Cue {
                    file: track(&set.files[0]),
                    gain: set.gain(0),
                    looping: true,
                    fade: 1.0,
                    sync: false,
                    overlap: 0.0,
                }))
            }
        }
    }

    /// Les jeux de combat du repère ; sinon la couche de combat du souterrain ; sinon ceux de la
    /// région ; sinon, faute de mieux, ceux du désert.
    fn pick_battle(&mut self, moment: &Moment, controller: Option<&Controller>, region: Option<&Region>) -> u32 {
        let scape = &moment.esm.soundscape;
        let usable = |form: &u32| scape.sets.get(form).is_some_and(|set| !set.files[0].is_empty());
        let own = scape.sets.get(&self.set).is_some_and(|set| set.kind == SetKind::Dungeon) && usable(&self.set);
        let desert = || scape.regions.values().find(|region| region.editor_id == DESERT);
        let lists = [
            controller.map(|c| c.battles.clone()),
            own.then(|| vec![self.set]),
            region.map(|r| r.battles.clone()),
            desert().map(|r| r.battles.clone()),
        ];
        let Some(list) = lists.into_iter().flatten().find(|list| list.iter().any(usable)) else { return 0 };
        let list: Vec<u32> = list.into_iter().filter(|form| usable(form)).collect();
        let last = self.battle;
        self.draw_but(&list, last)
    }

    /// Les phrases brèves d'une région : `DNAM` à `FNAM` minutes de jour, `ENAM` à `GNAM` de nuit.
    fn phrases(&mut self, desk: &mut Desk, moment: &Moment, region: Option<&Region>, dt: f32) {
        let Some(form) = region.map(|r| r.incidental).filter(|&form| form != 0) else { return };
        let Some(set) = moment.esm.soundscape.sets.get(&form) else { return };
        let night = !(6.0..20.0).contains(&moment.hour);
        let (range, sound) = match night {
            true => ((set.times[1], set.times[3]), set.outro),
            false => ((set.times[0], set.times[2]), set.intro),
        };
        let wait = |unit: f32| (range.0 + (range.1 - range.0).max(0.0) * unit).max(1.0) * 60.0;
        match self.phrase {
            // Passer d'une région à l'autre ne remet pas l'attente à zéro.
            Some((_, left)) if left > dt => self.phrase = Some((form, left - dt)),
            Some(_) => {
                self.punctuate(desk, sound);
                self.phrase = Some((form, wait(self.rng.unit())));
            }
            None => self.phrase = Some((form, wait(self.rng.unit()))),
        }
    }

    /// Un repère prend la parole : la phrase en cours s'efface.
    fn hush_phrases(&mut self, desk: &mut Desk) {
        if self.phrase.take().is_some() {
            self.stings.stop(desk, LEAVE);
        }
    }

    fn punctuate(&mut self, desk: &mut Desk, sound: u32) {
        self.stings.stop(desk, 1.0);
        if sound != 0 {
            self.stings.cue(desk, sound, Bus::Music, None);
        }
    }

    /// Amène ce qui joue à ce qu'on veut entendre.
    fn follow(&mut self, desk: &mut Desk, cue: Option<Cue>) {
        let playing = self.deck.as_ref();
        let Some(cue) = cue else {
            if let Some(deck) = self.deck.take() {
                // Le combat finit sur son propre fondu (`ENAM`, 3 s) : le lieu, sur le sien.
                desk.stop(deck.voice, if self.door { DOOR } else if deck.looping { CALM } else { LEAVE });
            }
            self.door = false;
            return;
        };
        let same = playing.is_some_and(|deck| deck.file == cue.file);
        let ending = playing.is_some_and(|d| !d.looping && cue.overlap > 0.0 && d.at + cue.overlap >= d.length);
        if same && !ending {
            self.door = false;
            return;
        }
        let clip = match desk.loader.fetch(&cue.file) {
            Fetch::Waiting => return,
            Fetch::Missing => {
                // Fichier absent : la place reste vide, et le morceau imposé s'oublie.
                if self.forced.cue.as_ref() == Some(&cue) {
                    self.forced.cue = None;
                }
                if let Some(deck) = self.deck.take() {
                    desk.stop(deck.voice, LEAVE);
                }
                return;
            }
            Fetch::Ready(clip) => clip,
        };
        let length = clip.seconds();
        // Un morceau plus court que deux recouvrements ne se croiserait qu'avec lui-même.
        let fade = match (ending, self.door) {
            (true, _) => cue.overlap.min(length / 2.0),
            (_, true) => DOOR,
            _ => cue.fade,
        };
        let sync = cue.sync && !ending;
        let old = self.deck.take();
        let follow = old.as_ref().filter(|_| sync).map_or(0, |deck| deck.voice);
        let play = Play { bus: Bus::Music, gain: cue.gain, looping: cue.looping, fade_in: fade, follow };
        let voice = desk.start(clip, play, None);
        let at = old.as_ref().filter(|_| sync).map_or(0.0, |deck| deck.at);
        if let Some(old) = old {
            desk.stop(old.voice, fade);
        }
        println!("[Audio] Musique : {}", cue.file);
        self.deck = Some(Deck { file: cue.file, voice, length, at, held: 0.0, looping: cue.looping });
        self.door = false;
    }

    fn draw(&mut self, list: &[u32]) -> u32 {
        let last = self.set;
        self.draw_but(list, last)
    }

    /// Un élément au hasard, jamais deux fois le même de suite.
    fn draw_but(&mut self, list: &[u32], last: u32) -> u32 {
        let others: Vec<u32> = list.iter().copied().filter(|&form| form != last).collect();
        let from = if others.is_empty() { list } else { &others };
        self.rng.pick(from).copied().unwrap_or(0)
    }

    /// Ce qui joue et pourquoi, pour la console.
    pub fn report(&self) -> Vec<String> {
        let deck = match &self.deck {
            Some(deck) => format!("{} ({:.0} s sur {:.0})", deck.file, deck.at, deck.length),
            None => "rien".to_string(),
        };
        let mut lines = vec![format!("Musique : {deck}")];
        if !self.why.is_empty() {
            lines.push(format!("Raison : {}.", self.why));
        }
        if let Some((_, left)) = self.phrase {
            lines.push(format!("Prochaine phrase dans {:.1} min.", left / 60.0));
        }
        lines
    }
}

/// Les jeux d'un lieu. À défaut de liste propre, l'opinion d'une faction choisit : à Goodsprings,
/// la guitare se tait si la ville en veut au joueur.
fn program<'a>(controller: &'a Controller, regard: &dyn Fn(u32) -> u32) -> &'a [u32] {
    if !controller.places.is_empty() {
        return &controller.places;
    }
    let opinion = if controller.faction == 0 { 0 } else { regard(controller.faction) };
    let list = match opinion {
        1 => &controller.enemy,
        2 => &controller.ally,
        3 => &controller.friend,
        _ => &controller.neutral,
    };
    if list.is_empty() { &controller.neutral } else { list }
}

#[cfg(test)]
#[path = "music/tests.rs"]
mod tests;
