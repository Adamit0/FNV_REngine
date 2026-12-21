//! Chaque tête a sa forme au repos. Deux habitants qui la partagent peuvent
//! cligner des yeux à des instants différents, y compris dans la même image.

use super::{Key, model_key, sibling};
use crate::formats::tri::{self, Morph};
use crate::game::people::{Crowd, Presence};
use crate::vfs::VirtualFileSystem;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

type Point = [f32; 3];
pub(crate) type Shapes = Arc<[Morph]>;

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
        count: usize,
        fit: impl FnOnce(&mut [Point]),
    ) {
        let Some(file) = self.files.get(key.path) else { return };
        let Some(slot) = self.models.get(&model_key(key.owner, key.hat, key.path)) else { return };
        let Some(tri) = file.get_or_init(|| tri::parse(&vfs.read_mesh(&sibling(key.path, "", "tri")).ok()?))
        else {
            return;
        };
        let Some(mut shapes) = tri.fit(count, fit) else { return };
        shapes.retain(|m| matches!(m.name.as_str(), "BlinkLeft" | "BlinkRight"));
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
    time: f64,
    weights: Vec<f32>,
}

impl Stage {
    pub(crate) fn advance(&mut self, dt: f32, crowd: &Crowd) {
        self.time += f64::from(dt.max(0.));
        self.weights.clear();
        for &i in crowd.on_stage() {
            let who = &crowd.people()[i];
            let weight = match who.presence {
                Presence::Here => {
                    // Deux références du même patron peuvent partir du même point.
                    let offset = who.reference.wrapping_mul(2_654_435_761) as f32 / u32::MAX as f32;
                    blink(self.time, (who.phase + offset).fract())
                }
                _ => 0.,
            };
            self.weights.push(weight);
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
        let weight = self.weights[rank];
        if weight == 0. {
            return rest;
        }
        scratch.clear();
        scratch.extend_from_slice(rest);
        for shape in shapes.iter() {
            for &(i, delta) in shape.deltas.iter() {
                let p = &mut scratch[i as usize];
                for k in 0..3 {
                    p[k] += weight * delta[k];
                }
            }
        }
        scratch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::people::Person;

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
        stage.parts.push(Some(Arc::from([Morph {
            name: "BlinkLeft".into(),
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
    #[ignore = "nécessite les données de Fallout New Vegas"]
    fn installed_face_closes_both_eyelids() {
        use crate::formats::esm;
        let data = std::env::var_os("FNV_DATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "C:/Program Files (x86)/Steam/steamapps/common/Fallout New Vegas/Data".into());
        let vfs = VirtualFileSystem::mount(&data).unwrap();
        let esm = esm::load(&data.join("FalloutNV.esm")).unwrap();
        let id = esm.forms_by_name["docmitchell"];
        let actor = esm.resolved_actor(id).unwrap();
        let body = esm.races[&actor.race].body(actor.female);
        let key = model_key(id, false, body.head.as_deref().unwrap());
        let tints = super::super::SkinTints::new(std::iter::once(key.as_str()));
        let head = super::super::read_model(&vfs, &esm, &key, &tints).unwrap();
        let mut stage = Stage::default();
        stage.parts.push(tints.motion.get(&key, 0));
        stage.weights.push(1.);
        let rest = &head.submeshes[0].positions;
        let mut scratch = Vec::new();
        let closed = stage.positions(0, 0, rest, &mut scratch);
        let moved = rest.iter().zip(closed).filter(|(a, b)| a != b).count();
        assert_eq!(moved, 40, "vingt sommets par paupière");
        assert!(closed.iter().flatten().all(|x| x.is_finite()));
    }
}
