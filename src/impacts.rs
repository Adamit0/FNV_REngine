//! Ce qu'un tir laisse voir : l'éclair au canon, et la gerbe là où la balle s'arrête.
//!
//! Les effets eux-mêmes sont ceux d'Adamit0 (`render::effects`) ; ce module décide seulement
//! lequel jouer, où, et dans quelle direction. La règle, du plus sûr au plus vague :
//!
//! - une balle qui traverse une nappe d'eau avant de s'arrêter fait une éclaboussure à la
//!   surface, et rien d'autre : le fond ne se voit pas ;
//! - un habitant touché saigne, sans laisser de marque, puisqu'il bouge ;
//! - un objet libre de bouger soulève une poussière, sans marque non plus ;
//! - le sol prend la matière Havok de son quadrant (`HeightField::material_at`), et sa vraie
//!   pente, mesurée sur le relief de part et d'autre du point ;
//! - le reste du décor (rochers, murs, carcasses) fait une gerbe de pierre tournée vers le
//!   tireur, faute de connaître sa matière et l'orientation de sa face.
//!
//! Le rayon du décor ne teste que les coques des modèles : sans le relief, une balle tirée vers
//! le sol ne s'arrêtait nulle part. `ground_hit` marche donc le long du tir contre le relief, par
//! pas de 32 unités affinés par dichotomie, en attendant le rayon exact contre les triangles du
//! sol qu'Adamit0 prépare dans `game/terrain.rs`.

use crate::App;
use crate::arms::Struck;
use crate::render::effects::Effect;

/// Pas de la marche contre le relief : un quart de carreau de terrain (128 unités).
const GROUND_STEP: f32 = 32.0;
/// Écart à partir duquel un point du décor n'est plus « sur le sol », en unités.
const ON_GROUND: f32 = 24.0;
/// Demi-écart des prises qui mesurent la pente du sol : un demi-carreau.
const SLOPE_SPAN: f32 = 64.0;
/// Où part l'éclair en vue subjective, depuis l'œil : devant, un peu à droite et un peu
/// plus bas, là où les armes du jeu placent leur bouche à l'écran.
const MUZZLE: [f32; 3] = [52.0, 7.0, -9.0];

/// La gerbe à jouer : son effet, son point, sa normale, et si elle marque la surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Splash {
    pub kind: Effect,
    pub at: [f32; 3],
    pub normal: [f32; 3],
    pub mark: bool,
}

/// Ce que la balle a rencontré, réduit à ce qui décide de l'effet.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Stop {
    Resident,
    Object,
    /// Le décor, avec la matière et la pente du sol quand le point est dessus.
    Scenery { ground: Option<(u8, [f32; 3])> },
}

/// Quel effet jouer pour une balle partie de `eye` vers `direction`, arrêtée à `distance`.
/// `water` est la cote de la nappe sous le point d'arrêt, s'il y en a une.
pub(crate) fn splash(eye: [f32; 3], direction: [f32; 3], distance: f32, stop: Stop, water: Option<f32>) -> Splash {
    let at: [f32; 3] = std::array::from_fn(|k| eye[k] + direction[k] * distance);
    let facing = direction.map(|v| -v);
    // La balle plonge sous la surface avant de s'arrêter : on ne voit que l'éclaboussure.
    if let Some(level) = water
        && eye[2] > level
        && at[2] < level
        && direction[2] < 0.0
    {
        let t = (level - eye[2]) / direction[2];
        let surface = [eye[0] + direction[0] * t, eye[1] + direction[1] * t, level];
        return Splash { kind: Effect::Water, at: surface, normal: [0.0, 0.0, 1.0], mark: false };
    }
    match stop {
        Stop::Resident => Splash { kind: Effect::Blood, at, normal: facing, mark: false },
        Stop::Object => Splash { kind: Effect::Dirt, at, normal: facing, mark: false },
        Stop::Scenery { ground: Some((material, normal)) } => {
            Splash { kind: Effect::from(material), at, normal, mark: true }
        }
        Stop::Scenery { ground: None } => Splash { kind: Effect::Stone, at, normal: facing, mark: true },
    }
}

impl App {
    /// Le premier point où un tir passe sous le relief, s'il y en a un avant `range`.
    pub(crate) fn ground_hit(&self, eye: [f32; 3], direction: [f32; 3], range: f32) -> Option<f32> {
        if self.scene.here != 0 || self.scene.heights.is_empty() {
            return None;
        }
        let below = |t: f32| {
            let x = eye[0] + direction[0] * t;
            let y = eye[1] + direction[1] * t;
            self.scene.heights.height_at(x, y).is_some_and(|h| eye[2] + direction[2] * t <= h)
        };
        let mut t = 0.0;
        while t < range {
            let next = (t + GROUND_STEP).min(range);
            if below(next) {
                let (mut above, mut under) = (t, next);
                for _ in 0..8 {
                    let middle = (above + under) * 0.5;
                    if below(middle) { under = middle } else { above = middle }
                }
                return Some(under);
            }
            t = next;
        }
        None
    }

    /// La matière et la pente du sol en `point`, si le point est bien posé dessus.
    fn ground_under(&self, point: [f32; 3]) -> Option<(u8, [f32; 3])> {
        if self.scene.here != 0 {
            return None;
        }
        let heights = &self.scene.heights;
        let h = |dx: f32, dy: f32| heights.height_at(point[0] + dx, point[1] + dy);
        if (h(0.0, 0.0)? - point[2]).abs() > ON_GROUND {
            return None;
        }
        let dzdx = (h(SLOPE_SPAN, 0.0)? - h(-SLOPE_SPAN, 0.0)?) / (2.0 * SLOPE_SPAN);
        let dzdy = (h(0.0, SLOPE_SPAN)? - h(0.0, -SLOPE_SPAN)?) / (2.0 * SLOPE_SPAN);
        let length = (dzdx * dzdx + dzdy * dzdy + 1.0).sqrt();
        let normal = [-dzdx / length, -dzdy / length, 1.0 / length];
        // Une cellule sans matière déclarée : de la terre, la plus courante de la Mojave.
        Some((heights.material_at(point[0], point[1]).unwrap_or(1), normal))
    }

    /// L'éclair à la bouche de l'arme du joueur.
    pub(crate) fn muzzle_flash(&mut self, eye: [f32; 3], forward: [f32; 3]) {
        let Some(renderer) = self.renderer.as_mut() else { return };
        let (right, up) = renderer.camera().screen_axes();
        let at = std::array::from_fn(|k| eye[k] + forward[k] * MUZZLE[0] + right[k] * MUZZLE[1] + up[k] * MUZZLE[2]);
        renderer.emit(Effect::Muzzle, at, forward);
    }

    /// L'éclair d'un habitant qui tire, de sa poitrine vers ce qu'il vise.
    pub(crate) fn resident_muzzle(&mut self, chest: [f32; 3], aim: [f32; 3]) {
        let Some(renderer) = self.renderer.as_mut() else { return };
        let to: [f32; 3] = std::array::from_fn(|k| aim[k] - chest[k]);
        let length = to.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        let direction = to.map(|v| v / length);
        // Un peu devant le corps, pour que l'éclair ne naisse pas dans le torse.
        let at = std::array::from_fn(|k| chest[k] + direction[k] * 40.0);
        renderer.emit(Effect::Muzzle, at, direction);
    }

    /// Le sang d'un habitant touché par un autre.
    pub(crate) fn resident_wound(&mut self, at: [f32; 3], from: [f32; 3]) {
        let Some(renderer) = self.renderer.as_mut() else { return };
        let to: [f32; 3] = std::array::from_fn(|k| from[k] - at[k]);
        let length = to.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        renderer.emit_with_mark(Effect::Blood, at, to.map(|v| v / length), false);
    }

    /// La gerbe là où une balle du joueur s'est arrêtée.
    pub(crate) fn show_impact(&mut self, eye: [f32; 3], direction: [f32; 3], struck: &Struck) {
        let (distance, stop) = match *struck {
            Struck::Reference(target, distance) => {
                let resident = self.scene.machine.facts_of(target).is_some();
                (distance, if resident { Stop::Resident } else { Stop::Object })
            }
            Struck::Scenery(distance) => {
                let at = std::array::from_fn(|k| eye[k] + direction[k] * distance);
                (distance, Stop::Scenery { ground: self.ground_under(at) })
            }
            Struck::Nothing => return,
        };
        let Some(renderer) = self.renderer.as_mut() else { return };
        let end: [f32; 3] = std::array::from_fn(|k| eye[k] + direction[k] * distance);
        let water = renderer.water_height_at(end[0], end[1]);
        let Splash { kind, at, normal, mark } = splash(eye, direction, distance, stop, water);
        renderer.emit_with_mark(kind, at, normal, mark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: [f32; 3] = [0.6, 0.0, -0.8];

    #[test]
    fn a_shot_into_water_only_splashes_at_the_surface() {
        let s = splash([0.0, 0.0, 100.0], DOWN, 200.0, Stop::Scenery { ground: None }, Some(20.0));
        assert_eq!(s.kind, Effect::Water);
        assert!((s.at[2] - 20.0).abs() < 1e-4 && (s.at[0] - 60.0).abs() < 1e-3);
        assert!(!s.mark);
    }

    #[test]
    fn water_below_the_stop_changes_nothing() {
        let s = splash([0.0, 0.0, 100.0], DOWN, 50.0, Stop::Resident, Some(20.0));
        assert_eq!(s.kind, Effect::Blood);
        assert!(!s.mark, "un habitant bouge : pas de marque");
    }

    #[test]
    fn the_ground_gives_its_material_and_slope() {
        let slope = [0.0, 0.6, 0.8];
        let s = splash([0.0, 0.0, 100.0], DOWN, 50.0, Stop::Scenery { ground: Some((9, slope)) }, None);
        assert_eq!((s.kind, s.normal, s.mark), (Effect::Wood, slope, true));
        let rock = splash([0.0, 0.0, 100.0], DOWN, 50.0, Stop::Scenery { ground: None }, None);
        assert_eq!((rock.kind, rock.normal), (Effect::Stone, [-0.6, -0.0, 0.8]));
    }
}
