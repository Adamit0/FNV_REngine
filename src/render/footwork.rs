//! Les pas d'un combattant : ceux que son corps sait faire, et ceux que le sol lui permet.

use super::*;
use crate::game::people::footwork::along;

impl Cast {
    /// L'allure de cet habitant quand il se déplace dans cette direction sans se tourner : `heading`
    /// est l'écart avec son regard, la gauche en plus. `None` si son corps n'a pas ce pas.
    pub fn sidling_pace(&self, reference: u32, heading: f32) -> Option<f32> {
        let person = self.resident(reference)?;
        let (animator, _) = self.animators.get(person)?;
        self.rig_of(person).moves.sidling_pace(self.build(person), animator.stance(), heading)
    }

    /// Jusqu'où il peut aller vers `goal` en ligne droite, sur le plan de marche.
    pub fn room(&self, from: [f32; 3], goal: [f32; 3]) -> [f32; 3] {
        along(&self.navigation, from, goal)
    }

    /// Où l'on peut aller de là en marchant au plus `span` unités : voir [`navigation::Navigation::within`].
    pub fn within(&self, from: [f32; 3], span: f32, open: impl Fn([f32; 3]) -> bool) -> Vec<([f32; 3], f32)> {
        self.navigation.within(from, span, open).into_iter().map(|(_, at, way)| (at, way)).collect()
    }

    /// Le déplace vers `goal`, les yeux sur `face` : voir [`people::Crowd::sidle`].
    pub fn sidle(&mut self, reference: u32, goal: [f32; 3], face: [f32; 3], pace: f32) {
        self.aim(reference, face);
        self.crowd.sidle(reference, goal, face, pace);
    }
}
