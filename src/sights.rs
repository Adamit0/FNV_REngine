//! Viser : le clic droit porte l'arme à l'œil.
//!
//! Le jeu a pour cela une pose (`1hpaimis.kf`, `2hraimis.kf`…) et ses tirs (`1hpattackrightis.kf`).
//! Elle aligne déjà l'arme sur le regard au centième près, mais pas en hauteur : chaque modèle porte un
//! nœud `##SightingNode` là où l'œil doit passer, deux à trois unités sous la caméra — 3,2 pour le 9 mm,
//! 1,8 pour le fusil à vermines. La vue subjective comble cet écart.
//!
//! `DNAM`+28 donne le champ de vision en visant : 65° pour un pistolet, 45° pour un fusil, 25° pour une
//! lunette, contre 75° d'ordinaire. Les armes à lunette n'ont pas de pose : on voit leur verre, dont le
//! modèle est dans `interface\hud`.

use std::sync::Arc;

use crate::App;
use crate::formats::esm::Weapon;
use crate::formats::nif::{BlendMode, NifModel};
use crate::game::vats::{clumsiness, in_hand};
use crate::render::ui::{Color, DrawList, Rect};

/// Le champ horizontal ordinaire du jeu (`fDefaultWorldFOV`), dont `DNAM`+28 est la réduction.
const ORDINARY: f32 = 75.0;
/// Le temps de porter l'arme à l'œil : celui des fondus d'action, faute de séquence.
const RAISING: f32 = 0.2;
/// À partir d'ici, on regarde par l'organe de visée : le réticule s'efface, la lunette apparaît.
pub(crate) const SIGHTED: f32 = 0.8;

/// Où en est la visée.
#[derive(Debug, Default)]
pub(crate) struct Sights {
    /// Le bouton est tenu.
    pub held: bool,
    /// De 0, l'arme à la hanche, à 1, à l'œil.
    pub level: f32,
    /// Le champ de vision vertical d'avant, en degrés, à rendre en baissant l'arme.
    base: Option<f32>,
}

impl Sights {
    fn after(&self, goal: f32, dt: f32) -> f32 {
        self.level + (goal - self.level).clamp(-dt / RAISING, dt / RAISING)
    }

    fn stick_gain(&self, base: f32, field: f32, goal: f32, dt: f32) -> f32 {
        let at = |t| {
            let view = narrowed(base, field, eased(self.after(goal, t))).clamp(5., 120.);
            gain(base, view.to_radians())
        };
        // Si l'arme termine sa course dans cette image, la suite se fait à champ constant.
        let moving = dt.min((goal - self.level).abs() * RAISING);
        // Quadrature de Gauss à deux points, exacte pour un polynôme de degré trois.
        let middle = moving * 0.5;
        let offset = middle / 3.0_f32.sqrt();
        let mean = (at(middle - offset) + at(middle + offset)) * 0.5;
        if moving < dt {
            let end = at(moving);
            end + (mean - end) * (moving / dt)
        } else {
            mean
        }
    }
}

fn gain(base: f32, view: f32) -> f32 {
    (view * 0.5).tan() / (base.to_radians() * 0.5).tan()
}

/// Le champ vertical en visant, en degrés : celui du monde, resserré comme le jeu resserre le sien.
fn narrowed(base: f32, sight: f32, level: f32) -> f32 {
    let tan = |degrees: f32| (degrees.to_radians() * 0.5).tan();
    let ratio = tan(sight) / tan(ORDINARY);
    let there = (tan(base) * ratio).atan().to_degrees() * 2.0;
    base + (there.min(base) - base) * level
}

/// Ce qui s'ajoute à la dispersion propre de l'arme.
fn spread_beyond(hip: f32, own: f32, sighted: f32, crouched: f32) -> f32 {
    (hip * (1.0 - sighted) + own) * crouched.clamp(0.0, 1.0)
}

/// Un fondu doux aux deux bouts.
fn eased(level: f32) -> f32 {
    level * level * (3.0 - 2.0 * level)
}

/// Une image posée dans la lunette, en unités de son modèle : à gauche, en haut, à droite, en bas, le haut
/// étant positif.
#[derive(Debug, Clone, PartialEq)]
struct Pane {
    edges: [f32; 4],
    uv: [f32; 4],
    /// Sans image, c'est un trait du réticule, de cette couleur.
    image: Option<String>,
    color: Color,
}

/// Une lunette : ce que son modèle dessine à plat devant l'œil.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Scope(Vec<Pane>);

/// La demi-hauteur de l'écran du jeu, dans les unités des lunettes : leur cadre noir fait 740 par 459.
const HALF_SCREEN: f32 = 459.0;

impl Scope {
    /// Lit les couches d'un modèle d'`interface\hud`.
    ///
    /// Les transparentes portent le réticule et le cache noir percé d'un rond, en un ou plusieurs
    /// rectangles, parfois en miroir (`scope01.nif`, le fusil Gauss). On laisse le cadre, que
    /// [`Scope::draw`] refait à la taille de l'écran ; les reflets, additifs, et la lentille, qui déforme
    /// l'image ; et l'ombre au bord du verre des deux plus vieux, une couronne sans image.
    pub(crate) fn read(model: &NifModel) -> Option<Scope> {
        let mut panes = Vec::new();
        for sub in model.submeshes.iter().filter(|sub| sub.material.blend != BlendMode::Additive) {
            let image = &sub.material.diffuse;
            if image.is_none() && sub.positions.iter().any(|p| p[0].abs() > 700.0) {
                continue;
            }
            // Les plus vieux modèles sont à plat dans XY, les autres debout dans XZ.
            let spans = |a: usize| sub.positions.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[a]), h.max(p[a])));
            let up = if spans(1).1 - spans(1).0 > 1.0 { 1 } else { 2 };
            // Le point rouge du fusil Gauss : un disque de quatre pixels, qu'un carré vaut bien.
            let ((l, r), (b, t)) = (spans(0), spans(up));
            if image.is_none() && r - l < 8.0 && t - b < 8.0 {
                panes.push(Pane { edges: [l, t, r, b], uv: [0.0; 4], image: None, color: tint(sub.colors.first()) });
                continue;
            }
            for t in sub.indices.chunks_exact(3) {
                let corner = |i: u32| {
                    let at = sub.positions.get(i as usize)?;
                    let uv = sub.uvs.get(i as usize).copied().unwrap_or_default();
                    Some(([at[0], at[up]], uv))
                };
                let (Some(a), Some(b), Some(c)) = (corner(t[0]), corner(t[1]), corner(t[2])) else { continue };
                let color = if image.is_some() { Color::WHITE } else { tint(sub.colors.get(t[0] as usize)) };
                let Some((edges, uv)) = half_of_a_rectangle([a, b, c]) else { continue };
                let same = |pane: &Pane| pane.image == *image && pane.edges.iter().zip(edges).all(|(a, b)| (a - b).abs() < 0.05);
                if !panes.iter().any(same) {
                    panes.push(Pane { edges, uv, image: image.clone(), color });
                }
            }
        }
        panes.iter().any(|pane| pane.image.is_some()).then_some(Scope(panes))
    }

    #[cfg(test)]
    pub(crate) fn images(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|pane| pane.image.as_deref())
    }

    /// Dessine la lunette par-dessus le monde, et du noir autour. On la règle sur la hauteur, pour que
    /// le rond reste rond en 16:9.
    pub(crate) fn draw(&self, list: &mut DrawList, canvas: Rect) {
        let scale = canvas.height * 0.5 / HALF_SCREEN;
        let (cx, cy) = (canvas.x + canvas.width * 0.5, canvas.y + canvas.height * 0.5);
        // Ce que couvrent les images : le reste est noir.
        let mut seen = [0.0f32; 4];
        for pane in self.0.iter().filter(|pane| pane.image.is_some()) {
            let [l, t, r, b] = pane.edges;
            seen = [seen[0].min(l), seen[1].max(t), seen[2].max(r), seen[3].min(b)];
        }
        let (left, top) = (cx + seen[0] * scale, cy - seen[1] * scale);
        let (right, bottom) = (cx + seen[2] * scale, cy - seen[3] * scale);
        let (far, low) = (canvas.x + canvas.width, canvas.y + canvas.height);
        // Les bandes mordent d'une unité sur l'image : sans cela, le monde passe par la jointure.
        for [x0, y0, x1, y1] in [
            [canvas.x, canvas.y, far, top + 1.0],
            [canvas.x, bottom - 1.0, far, low],
            [canvas.x, top, left + 1.0, bottom],
            [right - 1.0, top, far, bottom],
        ] {
            if x1 > x0 && y1 > y0 {
                list.rect(Rect::new(x0, y0, x1 - x0, y1 - y0), Color::BLACK);
            }
        }
        for pane in &self.0 {
            let [l, t, r, b] = pane.edges;
            let rect = Rect::new(cx + l * scale, cy - t * scale, (r - l) * scale, (t - b) * scale);
            match &pane.image {
                Some(image) => list.image_part(rect, image, pane.color, pane.uv),
                None => list.rect(rect, pane.color),
            }
        }
    }
}

fn tint(color: Option<&[u8; 4]>) -> Color {
    color.map_or(Color::BLACK, |c| Color::rgb8(c[0], c[1], c[2]))
}

/// Le rectangle, droit, dont ce triangle est la moitié, avec les coordonnées d'image de ses bords.
fn half_of_a_rectangle(corners: [([f32; 2], [f32; 2]); 3]) -> Option<([f32; 4], [f32; 4])> {
    let edge = |axis: usize, high: bool| {
        let found = corners.iter().copied().reduce(|a, b| if (b.0[axis] > a.0[axis]) == high { b } else { a });
        found.map(|(at, uv)| (at[axis], uv[axis]))
    };
    let ((l, u0), (r, u1)) = (edge(0, false)?, edge(0, true)?);
    let ((b, v1), (t, v0)) = (edge(1, false)?, edge(1, true)?);
    let near = |a: f32, b: f32| (a - b).abs() < 0.05;
    let square = |(at, _): &([f32; 2], [f32; 2])| (near(at[0], l) || near(at[0], r)) && (near(at[1], b) || near(at[1], t));
    (r > l && t > b && corners.iter().all(square)).then_some(([l, t, r, b], [u0, v0, u1, v1]))
}

impl App {
    /// La lunette, quand on regarde au travers.
    pub(crate) fn scope_in_view(&self) -> Option<Arc<Scope>> {
        (self.sights.level >= SIGHTED).then(|| self.viewmodel.scope()).flatten()
    }

    fn sight_field(&self) -> Option<f32> {
        let machine = &self.scene.machine;
        let weapon = self.scene.contents.weapons.get(&in_hand(machine));
        let gun = weapon.filter(|w| machine.player().weapon_out && (3..=9).contains(&w.anim_type));
        gun.filter(|_| self.seated.is_none()).map(|w| w.sight_field)
    }

    fn sight_goal(&self) -> f32 {
        if (self.sights.held || self.pad.aiming()) && !self.reloading() { 1.0 } else { 0.0 }
    }

    /// Le stick donne une vitesse pendant l'image, avant le tir et avant le zoom.
    /// Intégrer le gain sur cette durée évite de tourner trop loin à basse cadence en épaulant.
    pub(crate) fn stick_aiming_gain(&self, dt: f32) -> f32 {
        let goal = self.sight_goal();
        if self.sights.level != goal
            && let Some(field) = self.sight_field().filter(|&v| v > 0.)
            && let Some(renderer) = &self.renderer
        {
            let base = self.sights.base.unwrap_or_else(|| renderer.camera().fovy.to_degrees());
            return self.sights.stick_gain(base, field, goal, dt);
        }
        self.aiming_gain()
    }

    /// Une image : l'arme monte à l'œil ou redescend, et le champ de vision suit.
    pub(crate) fn tick_sights(&mut self, dt: f32, controlled: bool) {
        let Some(field) = self.sight_field().filter(|_| controlled) else {
            // Au corps à corps, le même bouton tient la garde.
            if !(controlled && self.brawling()) {
                self.sights.held = false;
            }
            return self.lower_sights();
        };
        let before = self.sights.level;
        self.sights.level = self.sights.after(self.sight_goal(), dt);
        let level = self.sights.level;
        let Some(renderer) = self.renderer.as_mut() else { return };
        if level <= 0.0 {
            if let Some(base) = self.sights.base.take() {
                renderer.set_field_of_view(base);
            }
            return;
        }
        let base = *self.sights.base.get_or_insert_with(|| renderer.camera().fovy.to_degrees());
        if level != before && field > 0.0 {
            renderer.set_field_of_view(narrowed(base, field, eased(level)));
        }
    }

    /// Baisse l'arme d'un coup : un menu, une machine ou le V.A.T.S. prend la vue.
    pub(crate) fn drop_sights(&mut self) {
        self.sights.held = false;
        self.lower_sights();
    }

    fn lower_sights(&mut self) {
        self.sights.level = 0.0;
        if let (Some(base), Some(renderer)) = (self.sights.base.take(), self.renderer.as_mut()) {
            renderer.set_field_of_view(base);
        }
    }

    /// La dispersion du prochain tir, en degrés.
    ///
    /// Le plugin donne les morceaux, pas la formule : la dispersion propre de l'arme, qui reste toujours ;
    /// celle de la hanche, qui disparaît en visant ; la maladresse et un bras estropié
    /// (`fGunSpreadArmBase`, un demi-degré), que rien n'efface. S'accroupir en retire 40 %
    /// (`fGunSpreadCrouchMult`), sauf à ce qui tient à l'arme.
    pub(crate) fn wavering(&self, weapon: &Weapon, form: u32) -> f32 {
        let data = &self.scene.contents;
        let machine = &self.scene.machine;
        let player = machine.player_form();
        let crippled = [27, 28].iter().any(|&arm| machine.limb(player, arm) == 0.0);
        let arm = if crippled { data.setting("fGunSpreadArmBase", 0.5) } else { 0.0 };
        let own = clumsiness(data, form, &self.current.skills).unwrap_or(0.0) + arm;
        let crouched = 1.0 + data.setting("fGunSpreadCrouchMult", -0.4) * self.stealth.level;
        weapon.min_spread + spread_beyond(weapon.hip_spread, own, self.sights.level, crouched)
    }

    /// La part du mouvement de la souris à garder : on vise plus finement dans un champ plus étroit.
    pub(crate) fn aiming_gain(&self) -> f32 {
        let field = self.renderer.as_ref().map(|renderer| renderer.camera().fovy);
        match (self.sights.base, field) {
            (Some(base), Some(now)) => gain(base, now),
            _ => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stick_turns_as_far_at_every_frame_rate_while_raising_or_lowering_the_scope() {
        let turn = |hz: u32, start: f32| {
            let mut sights = Sights { level: start, ..Default::default() };
            let (goal, dt) = (1. - start, 1. / hz as f32);
            let mut angle = 0.;
            for _ in 0..hz / 2 {
                angle += dt * sights.stick_gain(70., 25., goal, dt);
                sights.level = sights.after(goal, dt);
            }
            assert_eq!(sights.level, goal);
            angle
        };
        for start in [0., 1.] {
            let expected = turn(240, start);
            for hz in [30, 60, 120, 144] {
                assert!((turn(hz, start) - expected).abs() < 0.0001, "{hz} Hz");
            }
        }
    }

    #[test]
    fn the_stick_keeps_the_rest_of_a_long_frame_after_reaching_the_scope_limit() {
        for (start, goal) in [(1. / 3., 0.), (2. / 3., 1.), (0.1, 1.), (0.9, 0.)] {
            let sights = Sights { level: start, ..Default::default() };
            // Comparer une image de 100 ms à 120 petites tranches de la même durée totale.
            let expected = (0..120).map(|i| {
                let t = (i as f32 + 0.5) * 0.1 / 120.;
                let view = narrowed(70., 25., eased(sights.after(goal, t)));
                gain(70., view.to_radians())
            }).sum::<f32>() / 120.;
            let actual = sights.stick_gain(70., 25., goal, 0.1);
            assert!((actual - expected).abs() < 0.0006, "{start} → {goal}");
        }
    }

    #[test]
    fn the_view_narrows_like_the_game_and_never_widens() {
        assert_eq!(narrowed(70., 45., 0.), 70.);
        let rifle = narrowed(70., 45., 1.);
        assert!((rifle - 41.4).abs() < 0.2, "{rifle}");
        assert!(narrowed(70., 25., 1.) < rifle, "une lunette");
        assert_eq!(narrowed(70., 90., 1.), 70.);
        assert_eq!([0., 0.5, 1.].map(eased), [0., 0.5, 1.]);
    }

    #[test]
    fn aiming_and_crouching_steady_the_hand() {
        assert_eq!(spread_beyond(3., 0.5, 0., 1.), 3.5);
        assert_eq!(spread_beyond(3., 0.5, 1., 1.), 0.5, "la maladresse reste, l'arme à l'œil");
        assert!((spread_beyond(3., 0.5, 0., 0.6) - 2.1).abs() < 1e-5);
    }

    #[test]
    fn a_mirrored_half_keeps_its_direction() {
        // La moitié droite de `scope01.nif` : l'image y est lue à l'envers.
        let half = half_of_a_rectangle([([0., 443.], [0.5, 0.]), ([0., -443.], [0.5, 1.]), ([443., -443.], [1., 1.])]);
        assert_eq!(half, Some(([0., 443., 443., -443.], [0.5, 0., 1., 1.])));
        let left = half_of_a_rectangle([([-443., 443.], [1., 0.]), ([-443., -443.], [1., 1.]), ([0., 443.], [0.5, 0.])]);
        assert_eq!(left, Some(([-443., 443., 0., -443.], [1., 0., 0.5, 1.])));
        assert_eq!(half_of_a_rectangle([([0., 0.], [0.; 2]), ([10., 5.], [0.; 2]), ([0., 10.], [0.; 2])]), None, "un biais");
    }

    #[test]
    fn the_scope_covers_the_whole_screen() {
        let mut list = DrawList::default();
        let half = |x: f32| Pane { edges: [x - 200., 350., x + 200., -350.], uv: [0., 0., 1., 1.], image: Some("x.dds".into()), color: Color::WHITE };
        Scope(vec![half(-200.), half(200.)]).draw(&mut list, Rect::new(0., 0., 1707., 960.));
        let covered = |x: f32, y: f32| list.commands().any(|c| match c {
            crate::render::ui::Command::Rect { rect, .. } | crate::render::ui::Command::Image { rect, .. } => {
                x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height
            }
            _ => false,
        });
        for i in 0..=40 {
            for j in 0..=40 {
                let (x, y) = (1707. * i as f32 / 40., 960. * j as f32 / 40.);
                assert!(covered(x, y), "trou en {x} {y}");
            }
        }
    }
}
