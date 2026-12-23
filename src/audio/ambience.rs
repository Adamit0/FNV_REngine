//! Le fond d'un lieu : le souffle du désert, la rumeur du Strip, et ce qui y passe.
//!
//! Chaque cellule nomme un espace acoustique. Il donne un fond en boucle — quatre pour le désert, de
//! l'aube à la nuit — et une région, dont les bruits de passage (oiseaux, insectes, rafales) se tirent
//! au sort, chacun à ses heures et par son temps. La météo ajoute le sien, comme la pluie de Zion.

use crate::formats::esm::Sound;
use crate::formats::esm::soundscape::Region;

use super::bank::Rng;
use super::desk::{Desk, Moment, Play, Stings};
use super::loader::Fetch;
use super::mixer::Bus;

/// `fASFadeInTime` et `fASFadeOutTime` de `Fallout_default.ini`.
const RISE: f32 = 2.0;
const FALL: f32 = 10.0;
/// Le fond du lieu qu'une porte vient de fermer.
const DOOR: f32 = 1.0;
/// Bruits de passage simultanés, au plus.
const CROWD: usize = 6;
/// Ce que vaut une chance certaine, tirée une fois par seconde.
///
/// L'unité du plugin est établie (dix-millièmes de pourcent), le rythme des tirages ne l'est pas. Un
/// par seconde donne au désert un bruit toutes les trois secondes si tous étaient de saison, soit un
/// toutes les cinq à dix une fois retirés ceux qui n'ont pas l'heure ou le temps pour eux.
const CERTAIN: f32 = 1.0e8;

struct Bed {
    sound: u32,
    voice: u64,
}

pub struct Ambience {
    beds: Vec<Bed>,
    /// Le fichier tiré pour chaque fond demandé, le temps qu'il arrive.
    coming: Vec<(u32, String)>,
    passing: Stings,
    place: u32,
    second: f32,
    rng: Rng,
    space: String,
}

impl Default for Ambience {
    fn default() -> Self {
        Self {
            beds: Vec::new(),
            coming: Vec::new(),
            passing: Stings::default(),
            place: 0,
            second: 0.0,
            rng: Rng::new(0x5EA1),
            space: String::new(),
        }
    }
}

impl Ambience {
    /// Tout oublier : le mélangeur s'est déjà tu.
    pub fn reset(&mut self) {
        *self = Self { rng: std::mem::replace(&mut self.rng, Rng::new(0)), ..Self::default() };
    }

    pub fn update(&mut self, desk: &mut Desk, moment: &Moment, dt: f32) {
        let scape = &moment.esm.soundscape;
        let space = scape.acoustics_at(moment.place, moment.indoors, moment.position);
        let region = space.and_then(|space| scape.regions.get(&space.region));
        let fall = match self.place == moment.place {
            true => FALL,
            false => {
                self.passing.stop(desk, DOOR);
                DOOR
            }
        };
        self.place = moment.place;
        let name = space.map_or("", |space| space.editor_id.as_str());
        if name != self.space {
            println!("[Audio] Espace acoustique : {}", if name.is_empty() { "aucun" } else { name });
            self.space = name.to_string();
        }

        // Le fond, les boucles de la région, la météo.
        let mut wanted: Vec<u32> = Vec::new();
        if let Some(space) = space {
            let bed = space.beds[moment.part.min(3)];
            wanted.push(if bed != 0 { bed } else { space.beds[0] });
        }
        let looping = |id: &u32| desk.sounds.get(id).is_some_and(|sound| sound.looping());
        wanted.extend(self::heard(region, desk, moment).map(|(id, _)| id).filter(looping));
        if !moment.indoors {
            wanted.extend(moment.weather.iter().copied().filter(looping));
        }
        wanted.retain(|&id| id != 0);
        self.settle(desk, &wanted, fall);

        self.passing.update(desk, dt);
        if moment.paused {
            return;
        }
        self.second += dt;
        if self.second < 1.0 {
            return;
        }
        self.second = 0.0;
        let due: Vec<u32> = heard(region, desk, moment)
            .filter(|(id, _)| !desk.sounds[id].looping())
            .filter(|(_, chance)| self.rng.unit() * CERTAIN < *chance as f32)
            .map(|(id, _)| id)
            .collect();
        for id in due {
            if self.passing.count() >= CROWD {
                break;
            }
            let spot = self.around(&desk.sounds[&id], moment.position);
            self.passing.cue(desk, id, Bus::Ambience, Some(spot));
        }
    }

    /// Un endroit au hasard autour de l'auditeur, assez près pour s'entendre.
    fn around(&mut self, sound: &Sound, ear: [f32; 3]) -> [f32; 3] {
        let (sin, cos) = (self.rng.unit() * std::f32::consts::TAU).sin_cos();
        // Aux deux tiers de sa portée, la courbe la plus répandue ne laisse que 12 % du volume.
        let far = sound.min_distance + (sound.max_distance - sound.min_distance).max(0.0) * 0.6 * self.rng.unit();
        [ear[0] + cos * far, ear[1] + sin * far, ear[2] + 100.0]
    }

    /// Éteint les fonds qui ne sont plus d'ici et allume ceux qui le sont.
    fn settle(&mut self, desk: &mut Desk, wanted: &[u32], fall: f32) {
        self.beds.retain(|bed| {
            let stays = wanted.contains(&bed.sound);
            if !stays {
                desk.stop(bed.voice, fall);
            }
            stays
        });
        self.coming.retain(|(sound, _)| wanted.contains(sound));
        for &sound in wanted {
            if self.beds.iter().any(|bed| bed.sound == sound) {
                continue;
            }
            let path = match self.coming.iter().find(|(id, _)| *id == sound) {
                Some((_, path)) => path.clone(),
                None => {
                    let path = desk.variant(sound).unwrap_or_default();
                    self.coming.push((sound, path.clone()));
                    path
                }
            };
            if path.is_empty() {
                continue;
            }
            if let Fetch::Ready(clip) = desk.loader.fetch(&path) {
                let gain = desk.sounds.get(&sound).map_or(1.0, |sound| sound.fixed_gain());
                let play = Play { bus: Bus::Ambience, gain, looping: true, fade_in: RISE, follow: 0 };
                let voice = desk.start(clip, play, None);
                self.beds.push(Bed { sound, voice });
                self.coming.retain(|(id, _)| *id != sound);
            }
        }
    }

    pub fn report(&self) -> String {
        let name = if self.space.is_empty() { "aucun" } else { &self.space };
        format!("Ambiance : {name}, {} fond(s), {} bruit(s) de passage.", self.beds.len(), self.passing.count())
    }
}

/// Les bruits d'une région qui ont l'heure et le temps pour eux, avec leur chance.
fn heard<'a>(region: Option<&'a Region>, desk: &Desk, moment: &Moment) -> impl Iterator<Item = (u32, u32)> + 'a {
    // Trois météos ne se classent pas : le temps y est clair. Sous un toit, il n'y en a pas.
    let sky = if moment.sky == 0 { 1 } else { u32::from(moment.sky) };
    let fits = |entry: &&crate::formats::esm::soundscape::Passing| {
        (moment.indoors || entry.skies & sky != 0)
            && desk.sounds.get(&entry.sound).is_some_and(|sound| sound.heard_at(moment.hour))
    };
    let found: Vec<(u32, u32)> =
        region.into_iter().flat_map(|r| &r.passing).filter(fits).map(|entry| (entry.sound, entry.chance)).collect();
    found.into_iter()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::mpsc::channel;

    use super::*;
    use crate::audio::desk::Tension;
    use crate::audio::loader::Loader;
    use crate::audio::mixer::{Command, Start};
    use crate::formats::esm::soundscape::{Acoustics, Passing};
    use crate::formats::esm::{EsmContents, sound_flag};

    const WORLD: u32 = 1;

    struct Place {
        esm: EsmContents,
        loader: Loader,
        ambience: Ambience,
        voice: u64,
        weather: Vec<u32>,
    }

    impl Place {
        fn new() -> Self {
            let mut esm = EsmContents::default();
            let mut loader = Loader::default();
            let sounds: [(u32, u32, (f32, f32)); 6] = [
                (1, sound_flag::LOOP, (0.0, 0.0)),
                (2, sound_flag::LOOP, (0.0, 0.0)),
                (3, 0, (17.0, 5.0)),
                (4, 0, (0.0, 0.0)),
                (5, sound_flag::LOOP, (8.0, 10.0)),
                (6, sound_flag::LOOP, (0.0, 0.0)),
            ];
            for (id, flags, hours) in sounds {
                let sound = Sound { file: id.to_string(), flags, hours, max_distance: 1000.0, ..Default::default() };
                esm.sounds.insert(id, sound);
                loader.stock(&format!("sound\\{id}"), 1.0);
            }
            let scape = &mut esm.soundscape;
            scape.grounds.insert((WORLD, 0, 0), 9);
            scape.acoustics.insert(9, Acoustics { beds: [1, 0, 0, 2], region: 8, ..Default::default() });
            let passing = |sound, skies, chance| Passing { sound, skies, chance };
            scape.regions.insert(8, Region {
                passing: vec![passing(3, 0xF, 100_000_000), passing(4, 4, 100_000_000), passing(5, 1, 10_000_000)],
                ..Default::default()
            });
            Place { esm, loader, ambience: Ambience::default(), voice: 1, weather: Vec::new() }
        }

        /// Un nombre entier de secondes à cette heure et sous ce ciel.
        fn run(&mut self, place: u32, hour: f32, part: usize, sky: u8, seconds: usize) -> Vec<Command> {
            let (tx, rx) = channel();
            for _ in 0..seconds {
                let moment = Moment {
                    esm: &self.esm,
                    place,
                    indoors: false,
                    position: [10.0; 3],
                    hour,
                    part,
                    sky,
                    weather: &self.weather,
                    tension: Tension::Calm,
                    regard: &|_| 0,
                    paused: false,
                };
                let sounds: &HashMap<u32, Sound> = &self.esm.sounds;
                let mut desk =
                    Desk { commands: &tx, next_voice: &mut self.voice, loader: &mut self.loader, bank: None, sounds };
                self.ambience.update(&mut desk, &moment, 1.0);
            }
            rx.try_iter().collect()
        }
    }

    fn starts(orders: &[Command]) -> Vec<&Start> {
        orders.iter().filter_map(|o| if let Command::Start(start) = o { Some(&**start) } else { None }).collect()
    }

    fn fades(orders: &[Command]) -> Vec<f32> {
        orders.iter().filter_map(|o| if let Command::Stop { fade, .. } = o { Some(*fade) } else { None }).collect()
    }

    #[test]
    fn a_bed_follows_the_time_of_day() {
        let mut place = Place::new();
        let orders = place.run(WORLD, 12.0, 1, 2, 5);
        assert_eq!(starts(&orders).len(), 1, "le fond du jour est celui de l'aube, faute d'un autre");
        assert!(starts(&orders)[0].looping && starts(&orders)[0].fade_in == RISE);
        let orders = place.run(WORLD, 23.0, 3, 2, 1);
        assert_eq!(fades(&orders), [FALL]);
        assert_eq!(starts(&orders).iter().filter(|s| s.looping).count(), 1);
        let orders = place.run(2, 23.0, 3, 2, 1);
        assert!(fades(&orders).contains(&DOOR), "ailleurs, plus rien : {orders:?}");
        assert!(starts(&orders).is_empty());
    }

    #[test]
    fn passing_sounds_have_their_hours_and_their_weather() {
        let mut place = Place::new();
        let brief = |orders: &[Command]| starts(orders).iter().filter(|s| !s.looping).count();
        assert_eq!(brief(&place.run(WORLD, 12.0, 1, 2, 5)), 0);
        assert!(brief(&place.run(WORLD, 23.0, 3, 2, 5)) >= 3, "l'insecte de nuit passe minuit");
        assert!(brief(&place.run(WORLD, 12.0, 1, 4, 5)) >= 3, "la pluie");
        // La boucle de 8 h à 10 h, par temps clair seulement.
        let loops = |orders: &[Command]| starts(orders).iter().filter(|s| s.looping).count();
        assert_eq!(loops(&place.run(WORLD, 9.0, 1, 0, 1)), 1);
        assert_eq!(fades(&place.run(WORLD, 11.0, 1, 1, 1)), [FALL]);
    }

    #[test]
    fn the_weather_brings_its_own_loop() {
        let mut place = Place::new();
        place.weather = vec![6, 77];
        assert_eq!(starts(&place.run(WORLD, 12.0, 1, 2, 3)).len(), 2);
        place.weather.clear();
        assert_eq!(fades(&place.run(WORLD, 12.0, 1, 2, 1)), [FALL]);
    }
}
