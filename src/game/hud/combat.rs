//! Indicateurs temporaires du HUD. Les durées suivent le jeu, pas le temps
//! passé dans le Pip-Boy. Les tuiles sont créées une seule fois.
use crate::formats::esm::Standing;
use super::{AMMO_Y, EsmContents, HUD_ALT, HUD_MAIN, HudState, Message, TICK_WIDTH, TileId, Tiles};

const HIT_SLOTS: usize = 4;
const HIT_DURATION: f32 = 1.0;
/// Durée du déplacement du curseur d'expérience.
const XP_MERGE: f32 = 0.75;
/// « Niveau supérieur » paraît à une seconde ; en laisser autant pour le lire.
const XP_READ: f32 = 2.5;

#[derive(Debug, Clone)]
pub struct Enemy {
    pub name: String,
    pub health: f32,
    pub aimed: bool,
    pub alpha: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct Hit {
    /// Cap absolu vers l'attaquant. Le joueur peut encore tourner la tête.
    pub bearing: f32,
    pub left: f32,
}

#[derive(Default)]
pub struct Events {
    hits: Vec<Hit>,
    location: Option<(String, f32)>,
    xp: Option<Experience>,
    /// L'expérience à la dernière image ; inconnue après un chargement, qui n'est pas un gain.
    seen_xp: Option<i32>,
    pub target: Option<(u32, f32)>,
    pub aimed: Option<u32>,
    pub markers: super::Landmarks,
    destinations: std::collections::HashMap<u32, Standing>,
}

impl Events {
    /// Indexer les seules références utiles aux objectifs, une fois au
    /// chargement. Les intérieurs ont chacun leur repère, réservé à la
    /// cellule active. Un acteur animé reste prioritaire sur son point initial.
    pub fn new(esm: &EsmContents, world: &str) -> Self {
        let mut events = Self::default();
        let wanted: std::collections::HashSet<_> =
            esm.quests.values().flat_map(|q| &q.objectives).flat_map(|o| o.targets.iter().map(|t| t.form)).collect();
        let at = |place, position| Standing { place, position, yaw: 0.0 };
        if let Some(w) = esm.worldspace_by_editor_id(world) {
            for r in esm.references.iter().chain(&esm.actor_refs) {
                if r.worldspace == w.form_id && wanted.contains(&r.form_id) {
                    events.destinations.insert(r.form_id, at(0, r.position));
                }
            }
            for m in &esm.markers {
                if m.world == w.form_id && wanted.contains(&m.form) {
                    // Les marqueurs de carte ne portent que XY. Le cap et
                    // la distance horizontale de la boussole ignorent Z.
                    let [x, y] = m.position;
                    events.destinations.insert(m.form, at(0, [x, y, 0.]));
                }
            }
        }
        for (&cell, room) in &esm.interiors {
            for r in room.references.iter().chain(&room.actors) {
                if wanted.contains(&r.form_id) {
                    events.destinations.insert(r.form_id, at(cell, r.position));
                }
            }
        }
        events
    }

    /// Où le plugin pose cette cible.
    pub fn destination(&self, form: u32) -> Option<Standing> {
        self.destinations.get(&form).copied()
    }

    pub fn hit(&mut self, from: [f32; 3], player: [f32; 3]) {
        let bearing = (from[0] - player[0]).atan2(from[1] - player[1]).to_degrees();
        self.hits.retain(|hit| (hit.bearing - bearing).to_radians().cos() < 0.96);
        if self.hits.len() >= HIT_SLOTS {
            self.hits.remove(0);
        }
        self.hits.push(Hit { bearing, left: HIT_DURATION });
    }

    pub fn hits(&self) -> Vec<Hit> {
        self.hits.clone()
    }

    pub fn discover(&mut self, name: String) {
        self.location = Some((name, 4.0));
    }

    pub fn location(&self) -> Option<Message> {
        let (name, left) = self.location.as_ref()?;
        Some(Message { text: name.clone(), alpha: left.min(1.) })
    }

    pub fn xp(&self) -> Option<Experience> {
        self.xp
    }

    /// Annonce l'expérience gagnée depuis l'image précédente, quelle qu'en soit la source. Un gain qui
    /// en suit un autre avant la fin de son animation s'y ajoute : une quête finie d'un coup de feu
    /// montre un seul total.
    pub fn observe_xp(&mut self, xp: i32, bounds: Option<(u32, [i32; 2])>) {
        let before = self.seen_xp.replace(xp).unwrap_or(xp);
        let Some((level, [start, next])) = bounds.filter(|_| xp > before) else { return };
        let before = match self.xp {
            Some(shown) if shown.age < XP_MERGE && shown.level == level => shown.before,
            _ => before.max(0) as u32,
        };
        self.xp = Some(Experience { before, after: xp as u32, start: start as u32, next: next as u32, level, age: 0. });
    }

    /// Le panneau d'expérience est-il encore à lire ? L'écran de niveau attend qu'il le soit.
    pub fn announcing_xp(&self) -> bool {
        self.xp.is_some_and(|gain| gain.age < XP_READ)
    }

    pub fn tick(&mut self, dt: f32) {
        if let Some(gain) = &mut self.xp {
            gain.age += dt;
            if gain.age >= 4. {
                self.xp = None;
            }
        }
        self.hits.retain_mut(|hit| {
            hit.left -= dt;
            hit.left > 0.
        });
        if let Some((_, left)) = &mut self.location {
            *left -= dt;
            if *left <= 0. {
                self.location = None;
            }
        }
        if let Some((_, left)) = &mut self.target {
            *left -= dt;
            if *left <= 0. {
                self.target = None;
            }
        }
    }
}

/// Seuils et valeurs en points cumulés. Le producteur peut retirer le gain
/// après quatre secondes ou le remplacer par le gain suivant.
#[derive(Debug, Clone, Copy)]
pub struct Experience {
    pub before: u32,
    pub after: u32,
    pub start: u32,
    pub next: u32,
    pub level: u32,
    pub age: f32,
}

impl Experience {
    fn progress(self) -> Option<f32> {
        if self.after <= self.before || self.next <= self.start || !(0.0..4.0).contains(&self.age) {
            return None;
        }
        let value = self.before.saturating_sub(self.start) as f32
            + (self.after - self.before) as f32 * (self.age / XP_MERGE).min(1.);
        Some((value / (self.next - self.start) as f32).min(1.))
    }
}

pub(super) struct WeaponPanel {
    label: TileId,
    back: TileId,
    bar: TileId,
    pips: Option<TileId>,
}

impl WeaponPanel {
    pub fn build(t: &mut Tiles, root: TileId, rect: TileId, esm: &EsmContents) -> Option<Self> {
        let label = t.instantiate(rect, "template_justify_right_text")?;
        t.set(label, "string", esm.text("sStatsCNDAbbrev", "ÉTA"));
        t.set(label, "x", 117.);
        t.set(label, "y", AMMO_Y);
        let back = t.instantiate(rect, "template_meter_background")?;
        let bar = t.instantiate(rect, "template_meter_background")?;
        for tile in [back, bar] {
            t.set(tile, "x", 127.);
            t.set(tile, "y", AMMO_Y + 9.);
            t.set(tile, "width", 60.);
            t.set(tile, "height", 19.);
        }
        t.set(back, "alpha", 28.);
        t.set(bar, "alpha", 97.);
        let pips = t.find(root, "CNDArrows");
        Some(Self { label, back, bar, pips })
    }

    pub fn update(&self, t: &mut Tiles, condition: Option<f32>, x: f32, bottom: f32) {
        for tile in [self.label, self.back, self.bar].into_iter().chain(self.pips) {
            t.set(tile, "visible", condition.is_some());
        }
        if let Some(value) = condition {
            t.set(self.bar, "width", 60. * value.clamp(0., 1.));
            if let Some(pips) = self.pips {
                t.set(pips, "x", x + 164.);
                t.set(pips, "y", bottom + AMMO_Y + 8.);
                t.set(pips, "height", 22.);
                t.set(pips, "systemcolor", HUD_MAIN);
            }
        }
    }
}

struct EnemyPanel {
    rect: TileId,
    bracket: TileId,
    bar: TileId,
    name: TileId,
}

impl EnemyPanel {
    fn build(t: &mut Tiles, root: TileId) -> Option<Self> {
        let rect = t.find(root, "EnemyHealth")?;
        t.set(rect, "locus", true);
        t.set(rect, "systemcolor", HUD_ALT);
        let bracket = t.instantiate(rect, "template_enemy_health_bracket")?;
        let bar = t.instantiate(rect, "template_meter")?;
        let name = t.instantiate(rect, "template_justify_center_text")?;
        t.set(name, "x", 171.);
        t.set(name, "y", 28.);
        t.set(name, "wrapwidth", 390.);
        t.set(name, "wraplines", 2.);
        t.set(bar, "y", 0.);
        Some(Self { rect, bracket, bar, name })
    }

    fn update(&self, t: &mut Tiles, enemy: Option<&Enemy>, bottom: f32) {
        t.set(self.rect, "visible", enemy.is_some());
        let Some(e) = enemy else { return };
        t.set(self.rect, "x", t.screen().width * 0.5 - 175.);
        t.set(self.rect, "y", bottom + 43.);
        let width = (30. * e.health.clamp(0., 1.)).ceil() * TICK_WIDTH;
        t.set(self.bar, "width", width);
        t.set(self.bar, "x", 170. - 0.5 * width);
        t.set(self.name, "string", e.name.as_str());
        for id in [self.name, self.bar, self.bracket] {
            t.set(id, "alpha", 255. * e.alpha);
        }
    }
}

struct XpPanel {
    root: TileId,
    bracket: TileId,
    pointer: TileId,
    amount: TileId,
    label: TileId,
    level: TileId,
    next: TileId,
    up: TileId,
}

impl XpPanel {
    fn build(t: &mut Tiles, root: TileId) -> Option<Self> {
        let root = t.find(root, "XPMeter")?;
        let id = |name| t.find(root, name);
        Some(Self {
            root,
            bracket: id("XPBracket")?,
            pointer: id("XPPointer")?,
            amount: id("XPAmount")?,
            label: id("XPLabel")?,
            level: id("XPLastLevel")?,
            next: id("XPNextLevel")?,
            up: id("XPLevelUp")?,
        })
    }

    fn update(&self, t: &mut Tiles, gain: Option<Experience>, margin: [f32; 2]) {
        let progress = gain.and_then(Experience::progress);
        t.set(self.root, "visible", progress.is_some());
        let (Some(g), Some(progress)) = (gain, progress) else { return };
        t.set(self.root, "x", t.screen().width - margin[0] - 370.);
        t.set(self.root, "y", margin[1]);
        let min = t.num(self.pointer, "_x_min");
        let max = t.num(self.pointer, "_x_max");
        t.set(self.pointer, "x", min + (max - min) * progress);
        t.set(self.amount, "string", format!("+{}", g.after - g.before));
        t.set(self.level, "string", g.level.to_string());
        t.set(self.next, "string", g.level.saturating_add(1).to_string());
        let up = progress >= 1. && g.age >= 1.;
        for id in [self.bracket, self.pointer, self.amount, self.label, self.level, self.next, self.up] {
            let visible = if up { id != self.amount && id != self.label } else { id != self.up };
            t.set(id, "visible", visible);
            t.set(id, "alpha", (4. - g.age).min(1.) * 255.);
        }
    }
}

pub(super) struct Panels {
    enemy: Option<EnemyPanel>,
    location: Option<(TileId, TileId)>,
    xp: Option<XpPanel>,
    hits: Vec<TileId>,
    discovered: String,
}

impl Panels {
    pub fn build(t: &mut Tiles, root: TileId, esm: &EsmContents) -> Self {
        let location = t.find(root, "Region_Location").and_then(|rect| {
            let text = t.instantiate(rect, "template_justify_center_text")?;
            t.set(text, "wraplines", 3.);
            Some((rect, text))
        });
        let hits = (0..HIT_SLOTS)
            .filter_map(|_| {
                let id = t.instantiate(root, "template_hit_direction_indicator")?;
                t.set(id, "width", 168.);
                t.set(id, "height", 168.);
                t.set(id, "brightness", 255.);
                Some(id)
            })
            .collect();
        Self {
            enemy: EnemyPanel::build(t, root),
            xp: XpPanel::build(t, root),
            hits,
            location,
            discovered: esm.text("sDiscoveredText", "Vous avez découvert").to_owned(),
        }
    }

    pub fn update(&self, t: &mut Tiles, state: &HudState, margin: [f32; 2], bottom: f32) {
        let screen = t.screen();
        if let Some(panel) = &self.enemy {
            panel.update(t, state.enemy.as_ref(), bottom);
        }
        if let Some(panel) = &self.xp {
            panel.update(t, state.xp, margin);
        }
        if let Some((rect, text)) = self.location {
            t.set(rect, "visible", state.location.is_some());
            if let Some(msg) = &state.location {
                t.set(rect, "x", screen.width * 0.5);
                t.set(rect, "y", margin[1] + 30.);
                t.set(text, "wrapwidth", (screen.width - 2. * (margin[0] + 420.)).clamp(240., 620.));
                t.set(text, "alpha", msg.alpha * 255.);
                t.set(text, "string", format!("{}\n{}", self.discovered, msg.text));
            }
        }
        for (i, &id) in self.hits.iter().enumerate() {
            let hit = state.hits.get(i);
            t.set(id, "visible", hit.is_some());
            if let Some(hit) = hit {
                t.set(id, "x", screen.width * 0.5 - 84.);
                t.set(id, "y", screen.height * 0.5 - 84.);
                t.set(id, "rotateangle", (hit.bearing - state.heading - 90.).to_radians());
                t.set(id, "alpha", 255. * (hit.left * 2.).clamp(0., 1.));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_animates_and_expires() {
        let gain = Experience { before: 150, after: 180, start: 100, next: 200, level: 2, age: 0. };
        assert_eq!(gain.progress(), Some(0.5));
        assert_eq!(Experience { age: 1., ..gain }.progress(), Some(0.8));
        assert_eq!(Experience { age: 1., after: 210, ..gain }.progress(), Some(1.));
        assert_eq!(Experience { age: 4., ..gain }.progress(), None);
        assert_eq!(Experience { next: 100, ..gain }.progress(), None);
        assert_eq!(Experience { after: 149, ..gain }.progress(), None);
    }

    #[test]
    fn gains_are_seen_from_the_total_but_a_loaded_game_is_not_one() {
        let mut events = Events::default();
        let bounds = Some((1, [0, 200]));
        events.observe_xp(150, bounds);
        assert!(events.xp().is_none(), "150 points viennent de la sauvegarde");
        events.observe_xp(160, bounds);
        events.tick(0.5);
        events.observe_xp(210, bounds);
        let gain = events.xp().unwrap();
        assert_eq!((gain.before, gain.after, gain.level, gain.age), (150, 210, 1, 0.));
        events.tick(2.);
        assert!(events.announcing_xp());
        events.tick(1.);
        assert!(!events.announcing_xp());
        events.observe_xp(0, bounds);
        events.tick(1.);
        assert!(events.xp().is_none());
        events.observe_xp(40, None);
        assert!(events.xp().is_none(), "rien à montrer au dernier niveau");
    }

    #[test]
    fn hits_merge_by_bearing_and_expire_before_locations() {
        let mut events = Events::default();
        events.discover("Primm".into());
        for _ in 0..2 {
            events.hit([10., 0., 2.], [0.; 3]);
        }
        assert_eq!(events.hits.len(), 1);
        assert_eq!(events.hits[0].bearing, 90.);
        events.tick(1.0);
        assert!(events.hits.is_empty());
        events.tick(2.5);
        assert_eq!(events.location().unwrap().alpha, 0.5);
        events.tick(0.5);
        assert!(events.location().is_none());
    }
}
