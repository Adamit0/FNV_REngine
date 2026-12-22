//! Chaque tête a sa forme au repos. Deux habitants qui la partagent peuvent
//! cligner des yeux à des instants différents, y compris dans la même image.

use super::{Key, model_key, sibling};
use crate::formats::tri::{self, Morph};
use crate::formats::{lip, nif::NifTransform};
use crate::game::dialogue::Expression;
use crate::game::people::{Crowd, Presence};
use crate::vfs::VirtualFileSystem;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

type Point = [f32; 3];
pub(crate) type Shapes = Arc<[Target]>;

// L'ordre vient de TRDT, zéro désigne un visage neutre.
const EMOTIONS: [&str; 7] = ["Anger", "Disgust", "Fear", "Sad", "Happy", "Surprise", "Pained"];

enum Driver {
    Voice(usize),
    Emotion(u32),
}

/// Retrouver une fois au chargement la voie de chaque morphe. Les noms
/// absents d'une pièce sont normaux, les dents du haut sont même fixes.
pub(crate) struct Target {
    driver: Driver,
    deltas: Arc<[(u32, Point)]>,
}

impl Target {
    fn new(morph: Morph, frame: Option<NifTransform>) -> Option<Self> {
        let driver = if let Some(i) = lip::NAMES.iter().position(|&name| name == morph.name) {
            Driver::Voice(i)
        } else {
            let i = EMOTIONS.iter().position(|&name| name == morph.name)?;
            Driver::Emotion(1 + i as u32)
        };
        let mut deltas = morph.deltas;
        if deltas.is_empty() {
            return None;
        }
        if let Some(mut frame) = frame {
            // Un déplacement suit la rotation et l'échelle de la pièce,
            // jamais la translation du nœud racine, déjà dans le repos.
            frame.translation = [0.; 3];
            for (_, delta) in Arc::make_mut(&mut deltas) {
                *delta = frame.apply_point(*delta);
            }
        }
        Some(Self { driver, deltas })
    }

    /// Un .tri est clairsemé. Un parent absent apporte zéro, et le
    /// déplacement du milieu reste relatif à sa nouvelle position de repos.
    fn extend(&mut self, count: usize, parents: &[[u32; 2]]) {
        if parents.is_empty() {
            return;
        }
        let mut all = vec![[0.0; 3]; count + parents.len()];
        let mut deltas = self.deltas.to_vec();
        for &(i, delta) in &deltas {
            all[i as usize] = delta;
        }
        for (i, &[a, b]) in parents.iter().enumerate() {
            let delta = std::array::from_fn(|k| 0.5 * (all[a as usize][k] + all[b as usize][k]));
            if delta != [0.0; 3] {
                all[count + i] = delta;
                deltas.push(((count + i) as u32, delta));
            }
        }
        self.deltas = deltas.into();
    }

    fn weight(&self, pose: &Expression) -> f32 {
        match self.driver {
            Driver::Voice(i) => pose.voice.as_ref().map_or(0., |w| w[i]),
            Driver::Emotion(id) if id == pose.emotion => pose.strength,
            _ => 0.,
        }
    }
}

/// Un .tri par chemin, une adaptation par modèle, le temps du chargement
/// parallèle. Seuls les déplacements des pièces montées survivent à ce lot.
#[derive(Default)]
pub(crate) struct Library {
    files: HashMap<String, OnceLock<Option<tri::Tri>>>,
    models: HashMap<String, OnceLock<(usize, Shapes)>>,
}

impl Library {
    pub(crate) fn get(&self, key: &str, sub: usize) -> Option<Shapes> {
        let (index, shapes) = self.models.get(key)?.get()?;
        (*index == sub).then(|| shapes.clone())
    }

    pub(super) fn reserve(&mut self, key: Key) {
        self.files.entry(key.path.to_owned()).or_default();
        self.models.entry(model_key(key.owner, key.hat, key.path)).or_default();
    }

    pub(super) fn prepare(
        &self,
        vfs: &VirtualFileSystem,
        key: Key,
        sub: usize,
        (count, parents): (usize, &[[u32; 2]]),
        frame: Option<NifTransform>,
        fit: impl FnOnce(&mut [Point]),
    ) {
        let Some(file) = self.files.get(key.path) else { return };
        let Some(slot) = self.models.get(&model_key(key.owner, key.hat, key.path)) else { return };
        let Some(tri) = file.get_or_init(|| tri::parse(&vfs.read_mesh(&sibling(key.path, "", "tri")).ok()?))
        else {
            return;
        };
        let Some(morphs) = tri.fit(count, fit) else { return };
        let mut shapes: Vec<_> = morphs.into_iter().filter_map(|m| Target::new(m, frame)).collect();
        for target in &mut shapes {
            target.extend(count, parents);
        }
        if !shapes.is_empty() {
            let _ = slot.set((sub, shapes.into()));
        }
    }
}

/// Un battement par fenêtre de 4,8 s, décalée selon l'habitant. Le tirage
/// varie d'une fenêtre à l'autre sans dépendre du nombre d'images calculées
/// ni de l'ordre dans lequel les habitants entrent en scène.
fn blink(time: f64, phase: f32) -> f32 {
    let t = time / 4.8 + f64::from(phase);
    let seed =
        (t.floor() as u32).wrapping_mul(2_654_435_761).wrapping_add(phase.to_bits().wrapping_mul(1_664_525));
    let start = 1.2 + 2.4 * f64::from(seed) / f64::from(u32::MAX);
    let age = (t.fract() * 4.8 - start) as f32;
    // Fermeture vive, court contact, ouverture plus lente.
    (age / 0.06).min((0.20 - age) / 0.11).clamp(0., 1.)
}

#[derive(Default)]
pub(crate) struct Stage {
    pub(crate) parts: Vec<Option<Shapes>>,
    pub(crate) speaker: Option<(u32, Expression)>,
    time: f64,
    weights: Vec<Expression>,
}

fn eyelids(weight: f32) -> lip::Weights {
    let mut voice = [0.; lip::NAMES.len()];
    voice[16] = weight;
    voice[17] = weight;
    voice
}

impl Stage {
    pub(crate) fn advance(&mut self, dt: f32, crowd: &Crowd) {
        self.time += f64::from(dt.max(0.));
        self.weights.clear();
        for &i in crowd.on_stage() {
            let who = &crowd.people()[i];
            let mut pose = Expression::default();
            if who.presence == Presence::Here && (who.limp.is_some() || crowd.is_asleep(i)) {
                // Les yeux clos, et la bouche muette.
                pose.voice = Some(eyelids(1.0));
            } else if who.presence == Presence::Here {
                if let Some((_, current)) = self.speaker.filter(|(id, _)| *id == who.reference) {
                    pose = current;
                }
                // Les .lip portent déjà leurs propres clignements.
                if pose.voice.is_none() {
                    // Deux références du même patron peuvent partir du même point.
                    let offset = who.reference.wrapping_mul(2_654_435_761) as f32 / u32::MAX as f32;
                    let weight = blink(self.time, (who.phase + offset).fract());
                    if weight > 0. {
                        pose.voice = Some(eyelids(weight));
                    }
                }
            }
            self.weights.push(pose);
        }
    }

    /// Renvoyer directement le repos tant que rien ne bouge. Au premier
    /// déplacement, la copie de travail appartient au seul rendu en cours.
    pub(crate) fn positions<'a>(
        &self,
        rank: usize,
        part: usize,
        rest: &'a [Point],
        scratch: &'a mut Vec<Point>,
    ) -> &'a [Point] {
        let Some(shapes) = &self.parts[part] else { return rest };
        let pose = &self.weights[rank];
        if pose.voice.is_none() && (pose.emotion == 0 || pose.strength == 0.) {
            return rest;
        }
        scratch.clear();
        for shape in shapes.iter() {
            let weight = shape.weight(pose);
            if weight == 0. {
                continue;
            }
            if scratch.is_empty() {
                scratch.extend_from_slice(rest);
            }
            for &(i, delta) in shape.deltas.iter() {
                let p = &mut scratch[i as usize];
                for k in 0..3 {
                    p[k] += weight * delta[k];
                }
            }
        }
        if scratch.is_empty() { rest } else { scratch }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::people::Person;

    #[test]
    fn new_vertices_follow_sparse_morphs_without_moving_at_rest() {
        let mut shape = Target { driver: Driver::Voice(16), deltas: Arc::from([(0, [0., 0., -2.])]) };
        shape.extend(2, &[[0, 1], [1, 2]]);
        let mut stage = Stage::default();
        stage.parts.push(Some(Arc::from([shape])));
        stage.weights.push(Expression::default());
        let rest = [[0., 0., 2.], [2., 0., 2.], [1., 0., 2.1], [1.5, 0., 2.05]];
        let mut scratch = Vec::new();
        assert_eq!(stage.positions(0, 0, &rest, &mut scratch), rest);
        stage.weights[0].voice = Some(eyelids(1.));
        let closed = stage.positions(0, 0, &rest, &mut scratch);
        for (p, z) in closed.iter().zip([0., 2., 1.1, 1.55]) {
            assert!((p[2] - z).abs() < 1e-6);
        }
        stage.weights[0] = Expression::default();
        assert_eq!(stage.positions(0, 0, &rest, &mut scratch), rest);
    }

    #[test]
    fn blinking_is_reproducible_but_not_in_unison() {
        let trace = |phase| (0..1800).map(|i| blink(f64::from(i) / 60., phase)).collect::<Vec<_>>();
        let a = trace(0.1);
        assert_eq!(a, trace(0.1));
        assert_ne!(a, trace(0.2));
        let events = a.windows(2).filter(|w| w[0] == 0. && w[1] > 0.).count();
        assert!((5..=7).contains(&events));
        assert!(a.contains(&1.));
        assert!(a.iter().all(|&w| (0.0..=1.0).contains(&w)));
    }

    #[test]
    fn two_people_one_mesh_no_accumulation_and_no_blink_after_death() {
        let rest = [[1., 2., 3.]];
        let mut scratch = Vec::new();
        let mut stage = Stage::default();
        stage.parts.push(Some(Arc::from([Target {
            driver: Driver::Voice(16),
            deltas: Arc::from([(0, [0., 0., -1.])]),
        }])));
        let mut people = Vec::new();
        for i in 0..3 {
            let mut p = Person::new([i as f32, 0., 0.], 0., 1., 0, i);
            p.phase = 0.;
            p.reference = u32::from(i == 1);
            if i == 2 {
                p.presence = Presence::Fallen(1.);
            }
            people.push(p);
        }
        let mut crowd = Crowd::new(people);
        crowd.restage([0.; 3]);
        stage.advance(1.27, &crowd);
        assert_eq!(crowd.on_stage().len(), 3);
        for _ in 0..2 {
            for (rank, &i) in crowd.on_stage().iter().enumerate() {
                let moved = stage.positions(rank, 0, &rest, &mut scratch);
                if i == 0 {
                    assert_eq!(moved, &[[1., 2., 2.]]);
                } else {
                    assert!(std::ptr::eq(moved, rest.as_slice()));
                }
            }
        }
        stage.advance(0.3, &crowd);
        assert_eq!(stage.positions(0, 0, &rest, &mut scratch), &rest);
    }

    #[test]
    fn speech_follows_the_reference_and_combines_with_emotion_before_skinning() {
        let target = |name: &str, delta: Point| {
            Target::new(
                Morph { name: name.into(), deltas: Arc::from([(0, delta)]) },
                Some(NifTransform {
                    rotation: [[0., -1., 0.], [1., 0., 0.], [0., 0., 1.]],
                    translation: [13., -9., 5.],
                    scale: 2.,
                }),
            )
            .unwrap()
        };
        let mut stage = Stage::default();
        stage.parts.push(Some(Arc::from([
            target("Aah", [1., 0., 0.]),
            target("Happy", [0., 0., 2.]),
            target("Sad", [0., 5., 0.]),
            target("BlinkLeft", [3., 4., 5.]),
        ])));
        let mut a = Person::new([0.; 3], 0., 1., 0, 0);
        a.phase = 0.;
        a.reference = 2;
        let mut b = a.clone();
        b.reference = 3;
        let mut crowd = Crowd::new(vec![a, b]);
        crowd.restage([0.; 3]);
        let rest = [[4., 0., 5.]];
        let mut buf = Vec::new();
        let mut voice = eyelids(0.);
        voice[0] = 0.75;
        for speaker in [Some(2), Some(3), None] {
            stage.speaker =
                speaker.map(|id| (id, Expression { voice: Some(voice), emotion: 5, strength: 0.5 }));
            stage.advance(0., &crowd);
            for (rank, &index) in crowd.on_stage().iter().enumerate() {
                let moved = stage.positions(rank, 0, &rest, &mut buf);
                if speaker == Some(crowd.people()[index].reference) {
                    assert_eq!(moved, &[[4., 1.5, 7.]]);
                } else {
                    assert_eq!(moved, &rest);
                }
            }
        }
    }

    #[test]
    fn a_recorded_blink_replaces_the_spontaneous_one() {
        let mut who = Person::new([0.; 3], 0., 1., 0, 0);
        who.phase = 0.;
        let mut crowd = Crowd::new(vec![who]);
        crowd.restage([0.; 3]);
        let mut stage = Stage::default();
        stage.advance(1.27, &crowd);
        assert_eq!(stage.weights[0].voice.unwrap()[16], 1.);
        stage.speaker = Some((0, Expression { voice: Some(eyelids(0.25)), ..Default::default() }));
        stage.advance(0., &crowd);
        assert_eq!(stage.weights[0].voice.unwrap()[16], 0.25);
        stage.speaker = None;
        stage.advance(0., &crowd);
        assert_eq!(stage.weights[0].voice.unwrap()[16], 1.);
    }

    #[test]
    #[ignore = "nécessite les données de Fallout New Vegas"]
    fn installed_face_closes_both_eyelids() {
        use crate::formats::esm;
        let data = std::env::var_os("FNV_DATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(crate::vfs::default_data_path);
        let vfs = VirtualFileSystem::mount(&data).unwrap();
        let esm = esm::load(&data.join(crate::DEFAULT_ESM)).unwrap();
        let id = esm.forms_by_name["docmitchell"];
        let actor = esm.resolved_actor(id).unwrap();
        let body = esm.races[&actor.race].body(actor.female);
        let key = model_key(id, false, body.head.as_deref().unwrap());
        let tints = super::super::SkinTints::new(std::iter::once(key.as_str()));
        let head = super::super::read_model(&vfs, &esm, &key, &tints).unwrap();
        let mut stage = Stage::default();
        stage.parts.push(tints.motion.get(&key, 0));
        stage.weights.push(Expression { voice: Some(eyelids(1.)), ..Default::default() });
        let rest = &head.submeshes[0].positions;
        let mut scratch = Vec::new();
        let closed = stage.positions(0, 0, rest, &mut scratch);
        let moved = rest.iter().zip(closed).filter(|(a, b)| a != b).count();
        assert_eq!(moved, 40, "vingt sommets par paupière");
        assert!(closed.iter().flatten().all(|x| x.is_finite()));

        let mut fine = super::super::SkinTints::new(std::iter::once(key.as_str()));
        fine.detail = 2;
        let model = super::super::read_model(&vfs, &esm, &key, &fine).unwrap();
        let dense = &model.submeshes[0].positions;
        assert!(dense.len() > rest.len());
        assert_eq!(&dense[..rest.len()], rest);
        stage.parts[0] = fine.motion.get(&key, 0);
        let mut work = Vec::new();
        let moved = stage.positions(0, 0, dense, &mut work);
        assert_eq!(&moved[..closed.len()], closed);
        assert_ne!(&moved[rest.len()..], &dense[rest.len()..]);
        stage.weights[0] = Expression::default();
        assert_eq!(stage.positions(0, 0, dense, &mut work), dense);
    }

    #[test]
    #[ignore = "nécessite les données de Fallout New Vegas"]
    fn installed_face_eyes_teeth_and_tongue_follow_their_own_channels() {
        use super::super::{SkinTints, read_model};
        use crate::formats::esm;
        let data = std::env::var_os("FNV_DATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(crate::vfs::default_data_path);
        let vfs = VirtualFileSystem::mount(&data).unwrap();
        let esm = esm::load(&data.join(crate::DEFAULT_ESM)).unwrap();
        let id = esm.forms_by_name["docmitchell"];
        let actor = esm.resolved_actor(id).unwrap();
        let body = esm.races[&actor.race].body(actor.female);
        let keys: Vec<_> =
            body.eyes.iter().chain(&body.mouth).flatten().map(|s| model_key(id, false, s)).collect();
        assert_eq!(keys.len(), 6);
        let tints = SkinTints::new(keys.iter().map(String::as_str));
        let mut stage = Stage::default();
        // L'intérieur de la bouche a bien un morphe Aah, mais ses
        // déplacements sont tous nuls. Seul BigAah l'ouvre ici.
        for channel in [0, 1, 25] {
            let mut voice = eyelids(0.);
            voice[channel] = 0.6;
            stage.weights.push(Expression { voice: Some(voice), ..Default::default() });
        }
        let mut buf = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let model = read_model(&vfs, &esm, key, &tints).unwrap();
            stage.parts.push(tints.motion.get(key, 0));
            let rest = &model.submeshes[0].positions;
            for (rank, expected) in
                [matches!(i, 3 | 5), matches!(i, 2 | 3 | 5), i < 2].into_iter().enumerate()
            {
                let moved = stage.positions(rank, i, rest, &mut buf);
                assert_eq!(moved != rest, expected, "pièce {i}, mouvement {rank}");
                assert!(moved.iter().flatten().all(|v| v.is_finite()));
            }
        }
    }
}
