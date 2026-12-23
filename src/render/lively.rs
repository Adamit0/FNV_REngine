//! Les animations améliorées des habitants : voir [`crate::game::poise`].

use super::*;
use crate::game::poise::Bearing;
use crate::game::ragdoll::Surroundings;

/// Plus loin, on ne distingue plus un pied posé d'un pied qui flotte : une trentaine de mètres.
const NEARBY: f32 = 2200.0;

impl Cast {
    /// Sonde le sol sous les pieds de ceux qui sont en scène. À appeler avant de les animer.
    pub fn feel(&mut self, eye: [f32; 3], around: Surroundings) {
        if !self.lively {
            return;
        }
        let Cast { crowd, poises, .. } = self;
        crowd.on_stage().to_vec().into_par_iter().map(|person| {
            let who = &crowd.people()[person];
            let near = (0..3).map(|a| (who.position[a] - eye[a]).powi(2)).sum::<f32>() < NEARBY * NEARBY;
            let up = who.presence == people::Presence::Here && who.sitting.is_none();
            (person, (near && up).then(|| poises[person].felt(around, who.position)))
        }).collect::<Vec<_>>().into_iter().for_each(|(person, found)| poises[person].ground(found));
    }

    /// Corrige la pose d'un habitant.
    pub(super) fn enliven(&self, poise: &mut Poise, person: usize, matrix: &[[f32; 4]; 4], world: &mut [nif::NifTransform]) {
        let who = &self.crowd.people()[person];
        let Some(anatomy) = self.rig_of(person).anatomy.as_ref() else { return };
        if !self.lively || who.presence != people::Presence::Here || self.morgue.pose(person).is_some() {
            return;
        }
        let animator = self.animators.get(person).map(|(animator, _)| animator);
        let laid = who.limp.is_some() || self.crowd.is_asleep(person) || animator.is_some_and(|a| a.rising());
        let bearing = Bearing {
            afoot: who.sitting.is_none() && !laid,
            armed: animator.is_some_and(|a| a.holding()),
        };
        poise.apply(anatomy, world, matrix, bearing, self.elapsed);
    }

    fn poise_of(&mut self, reference: u32) -> Option<&mut Poise> {
        let person = self.resident(reference)?;
        self.poises.get_mut(person)
    }

    /// Un coup l'ébranle : voir [`Poise::jolt`].
    pub fn jolt(&mut self, reference: u32, point: [f32; 3], direction: [f32; 3], strength: f32) {
        if let Some(poise) = self.poise_of(reference) {
            poise.jolt(point, direction, strength);
        }
    }

    /// Il tend la main vers ce qu'il ouvre.
    pub fn reach(&mut self, reference: u32, point: [f32; 3]) {
        if let Some(poise) = self.poise_of(reference) {
            poise.reach(point, true);
        }
    }

    /// Il vise ce point : à redire à chaque image.
    pub(super) fn aim(&mut self, reference: u32, point: [f32; 3]) {
        if let Some(poise) = self.poise_of(reference) {
            poise.aim_at(point);
        }
    }
}
