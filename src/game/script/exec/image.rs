//! Les effets d'image que les scripts posent et retirent (`ApplyImageSpaceModifier`).

use super::Machine;
use crate::formats::esm::image::Grade;

/// Un effet d'image en cours.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Visual {
    form: u32,
    elapsed: f32,
    strength: f32,
}

impl Machine {
    /// Pose un effet, ou le reprend depuis son début s'il jouait déjà.
    pub fn show_effect(&mut self, form: u32, strength: f32) {
        if self.image_effects.contains_key(&form) {
            self.drop_effect(form);
            self.visuals.push(Visual { form, elapsed: 0.0, strength });
        }
    }

    pub(super) fn drop_effect(&mut self, form: u32) {
        self.visuals.retain(|v| v.form != form);
    }

    pub(super) fn shows_effect(&self, form: u32) -> bool {
        self.visuals.iter().any(|v| v.form == form)
    }

    /// Avance les effets animés, et laisse tomber ceux qui sont finis.
    ///
    /// À part du tour des scripts : un menu de dialogue arrête les minuteries des quêtes, mais il ne
    /// fige pas à l'écran le flou d'un réveil.
    pub fn advance_image(&mut self, dt: f32) {
        let effects = &self.image_effects;
        self.visuals.retain_mut(|visual| {
            visual.elapsed += dt;
            let Some(effect) = effects.get(&visual.form) else { return false };
            effect.duration.is_none_or(|duration| visual.elapsed < duration)
        });
    }

    /// Ce que l'image doit montrer, tous les effets réunis.
    pub fn grade(&self) -> Grade {
        let mut grade = Grade::default();
        for visual in &self.visuals {
            if let Some(effect) = self.image_effects.get(&visual.form) {
                grade.add(&effect.at(visual.elapsed, visual.strength));
            }
        }
        grade
    }
}
