//! Les coups et les souffles sur ce qui se détruit : voir [`Machine::damage_object`].
//!
//! [`Machine::damage_object`]: crate::game::script::Machine::damage_object

use crate::App;

/// Un coup compte pour une chose s'il arrive à moins de ça de sa boîte : le plugin l'arrondit à l'unité,
/// et un projecteur d'hologrammes n'en fait que douze de large.
const NEAR: f32 = 6.0;

impl App {
    /// Un coup arrive en `at` : il abîme la chose qui s'y trouve.
    pub(crate) fn batter_at(&mut self, at: [f32; 3], weapon: u32) {
        let (contents, here) = (self.scene.contents.clone(), self.scene.here);
        let machine = &mut self.scene.machine;
        let struck = contents.wreck_sites.iter().filter(|(form, site)| site.place == here && machine.can_break(**form))
            .map(|(&form, site)| (site.distance(&contents.wrecks[&site.base], at), form))
            .filter(|&(far, _)| far <= NEAR)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if let Some((_, form)) = struck {
            machine.batter(form, weapon);
        }
    }

    /// Un souffle parti de `heart` abîme ce qu'il atteint. `reach` dit la part qui arrive à une distance.
    pub(crate) fn blast_wrecks(&mut self, damage: f32, heart: [f32; 3], through: bool, reach: &dyn Fn(f32) -> f32) {
        let (contents, here) = (self.scene.contents.clone(), self.scene.here);
        let mut hurt: Vec<(u32, f32)> = contents.wreck_sites.iter().filter(|(_, site)| site.place == here).filter_map(|(&form, site)| {
            let kind = &contents.wrecks[&site.base];
            let share = reach(site.distance(kind, heart));
            if share <= 0.0 || !self.scene.machine.can_break(form) {
                return None;
            }
            // Sa propre masse arrête la vue : on regarde jusqu'à sa surface.
            let to = site.heart(kind);
            let near: [f32; 3] = std::array::from_fn(|k| heart[k] + (to[k] - heart[k]) * 0.5);
            (through || self.in_sight(heart, near)).then_some((form, damage * share))
        }).collect();
        hurt.sort_unstable_by_key(|&(form, _)| form);
        for (form, by) in hurt {
            self.scene.machine.damage_object(form, by);
        }
    }
}
