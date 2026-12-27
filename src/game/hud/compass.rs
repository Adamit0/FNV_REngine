//! Les lieux voisins sur la bande de la boussole. Regarder un repère ne le découvre
//! pas : c'est toujours la visite ou le script qui l'inscrit sur la carte du Pip-Boy.

use std::collections::HashSet;

use crate::formats::esm::{CELL_SIZE, EsmContents};
use crate::game::tile::{TileId, Tiles};

const LIMIT: usize = 8;
// La pointe sous la jauge se termine entre les colonnes 162 et 167 du crochet
// gauche de 512 pixels. Elle ne coïncide pas avec le milieu de la bande.
const POINTER: f32 = 165.0;

#[derive(Debug, Clone, Copy)]
struct Place {
    bearing: f32,
    distance: f32,
    known: bool,
}

/// À trois cellules, six autres lieux au plus autour des 183 repères actifs de la
/// carte de base. Garder les huit plus proches entre deux lieux, sans allouer par image.
#[derive(Debug, Clone, Default)]
pub struct Landmarks {
    places: [Option<Place>; LIMIT],
    threats: [Option<f32>; LIMIT],
    goals: [Option<f32>; LIMIT],
    destination: Option<f32>,
}

impl Landmarks {
    pub fn copy_targets(&mut self, other: &Self) {
        self.threats = other.threats;
        self.goals = other.goals;
    }

    pub fn hostile(&mut self, bearing: f32) {
        if let Some(slot) = self.threats.iter_mut().find(|x| x.is_none()) {
            *slot = Some(bearing);
        }
    }

    /// Le repère personnel garde sa place même en suivant huit objectifs.
    /// Sur le seuil lui-même, il n'y a pas de direction à indiquer.
    pub fn walk_from(&mut self, from: [f32; 3], to: [f32; 3]) {
        let (x, y) = (to[0] - from[0], to[1] - from[1]);
        self.destination = (x.is_finite() && y.is_finite() && (x != 0. || y != 0.))
            .then(|| x.atan2(y).to_degrees());
    }

    pub fn objective(&mut self, bearing: f32) {
        if let Some(slot) = self.goals.iter_mut().find(|x| x.is_none()) {
            *slot = Some(bearing);
        }
    }

    pub fn nearby(
        esm: &EsmContents,
        world: &str,
        [x, y, _]: [f32; 3],
        hidden: &HashSet<u32>,
        known: &HashSet<u32>,
    ) -> Self {
        let mut places = Self::default();
        let Some(world) = esm.worldspace_by_editor_id(world) else { return places };
        for m in &esm.markers {
            if m.world != world.form_id {
                continue;
            }
            let (dx, dy) = (m.position[0] - x, m.position[1] - y);
            let d2 = dx * dx + dy * dy;
            if !(d2 > 0.0 && d2 <= (3.0 * CELL_SIZE).powi(2)) || hidden.contains(&m.form) {
                continue;
            }
            let distance = d2.sqrt();
            let slot = places.places.partition_point(|p| p.is_some_and(|p| p.distance <= distance));
            if slot == places.places.len() {
                continue;
            }
            places.places[slot..].rotate_right(1);
            places.places[slot] = Some(Place {
                bearing: dx.atan2(dy).to_degrees(),
                distance,
                known: m.visible || known.contains(&m.form),
            });
        }
        places
    }
}

pub(super) struct Compass {
    window: TileId,
    icons: Vec<TileId>,
    unknown: String,
    threats: Vec<TileId>,
    goals: Vec<TileId>,
    destination: Option<TileId>,
}

impl Compass {
    pub(super) fn build(tiles: &mut Tiles, parent: TileId) -> Option<Self> {
        let window = tiles.instantiate(parent, "template_compass_window")?;
        tiles.set(window, "x", 15.);
        tiles.set(window, "y", 67.);
        tiles.set(window, "tile", true);
        tiles.set(window, "clipwindow", true);
        let mut icons = Vec::new();
        let mut unknown = String::new();
        if let Some(group) = tiles.instantiate(window, "template_compass_icon_group") {
            // Les lettres occupent le milieu de la bande. Placer les lieux sous le trait.
            tiles.set(group, "y", tiles.num(group, "y") + tiles.num(window, "height") * 0.5);
            for _ in 0..LIMIT {
                let Some(icon) = tiles.instantiate(group, "template_compass_icon_marker") else { break };
                if icons.is_empty() {
                    unknown = tiles.get(icon, "filename").text();
                }
                icons.push(icon);
            }
        }
        let threats = (0..LIMIT).filter_map(|_| {
            let id = tiles.instantiate(window, "compass_npc_icon")?;
            tiles.set(id, "systemcolor", super::HUD_ALT);
            tiles.set(id, "y", 12.);
            tiles.set(id, "height", 22.);
            tiles.set(id, "width", 22.);
            tiles.set(id, "clips", true);
            Some(id)
        }).collect();
        let mut arrow = |template: &str, width: f32, y: f32| {
            let id = tiles.instantiate(window, template)?;
            tiles.set(id, "width", width);
            tiles.set(id, "height", 44.);
            tiles.set(id, "y", y);
            tiles.set(id, "clips", false);
            Some(id)
        };
        let goals = (0..LIMIT).filter_map(|_| arrow("template_compass_icon_quest", 36., 38.)).collect();
        // La flèche de quête recouvre celle du joueur. Élargir la seconde sous la jauge de vie.
        let destination = arrow("template_compass_icon_player", 64., 30.);
        Some(Self { window, icons, unknown, threats, goals, destination })
    }

    pub(super) fn update(&self, tiles: &mut Tiles, heading: f32, places: &Landmarks) {
        let strip = tiles.num(self.window, "filewidth").max(1.0);
        let window = tiles.num(self.window, "width");
        let anchor = POINTER - tiles.num(self.window, "x");
        let centre = heading.rem_euclid(360.0) / 360.0 * strip;
        tiles.set(self.window, "cropoffsetx", (centre - anchor).rem_euclid(strip));
        for (&id, &bearing) in self.threats.iter().zip(&places.threats) {
            let x = bearing.and_then(|b| offset(b, heading, strip, window, anchor));
            tiles.set(id, "visible", x.is_some());
            if let Some(x) = x {
                tiles.set(id, "_Heading", x - 9.);
            }
        }
        let mut arrow = |id, goal: Option<f32>, tip: f32| {
            tiles.set(id, "visible", goal.is_some());
            if let Some(b) = goal {
                let delta = (b - heading + 180.).rem_euclid(360.) - 180.;
                let x = (anchor + delta * strip / 360.).clamp(16., (window - 55.).max(16.));
                tiles.set(id, "_Heading", x - tip);
            }
        };
        for (&id, &goal) in self.goals.iter().zip(&places.goals) {
            arrow(id, goal, 11.);
        }
        if let Some(id) = self.destination {
            // Les deux pointes doivent rester au même cap, même au bord de la bande.
            arrow(id, places.destination, 11. + (64. - 36.) * (19. / 64.));
        }
        for (&icon, place) in self.icons.iter().zip(&places.places) {
            let x = place.and_then(|p| offset(p.bearing, heading, strip, window, anchor));
            tiles.set(icon, "visible", x.is_some());
            if let (Some(x), Some(p)) = (x, place) {
                let file = if p.known {
                    r"Interface\HUD\glow_hud_compass_landmark_discovered.dds"
                } else {
                    &self.unknown
                };
                tiles.set(icon, "filename", file);
                // Les deux triangles sont centrés à 19 pixels du bord de leur texture de 64.
                tiles.set(icon, "_Heading", x - tiles.num(icon, "width") * (19.0 / 64.0));
                tiles.set(icon, "_Distance", p.distance);
            }
        }
    }
}

/// Le nord est la couture de la bande. De 359° à 1° il n'y a que deux degrés.
fn offset(bearing: f32, heading: f32, strip: f32, window: f32, anchor: f32) -> Option<f32> {
    let delta = (bearing - heading + 180.0).rem_euclid(360.0) - 180.0;
    let x = anchor + strip * delta / 360.0;
    (strip >= window && (0.0..=window).contains(&x)).then_some(x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Worldspace, map::Marker};

    #[test]
    fn crossing_north_keeps_the_same_centre_as_the_strip() {
        let x = |bearing, heading| offset(bearing, heading, 1024.0, 345.0, 145.0);
        assert_eq!(x(0.0, 360.0), Some(145.0));
        assert_eq!(x(180.0, 0.0), None);
        assert_eq!(x(0.0, f32::NAN), None);
        assert!(x(1.0, 359.0).unwrap() > 145.0);
        assert!(x(-1.0, 1.0).unwrap() < 145.0);
        for heading in 0..360 {
            let h = heading as f32;
            let start = (h / 360.0 * 1024.0 - 145.0).rem_euclid(1024.0);
            for bearing in -180..180 {
                let b = bearing as f32;
                let at = (b / 360.0 * 1024.0 - start).rem_euclid(1024.0);
                match x(b, h) {
                    Some(pixel) => assert!((pixel - at).abs() < 0.001),
                    None => assert!(at > 345.0),
                }
            }
        }
    }

    #[test]
    fn the_personal_marker_does_not_replace_a_quest_or_point_north_on_arrival() {
        let mut marks = Landmarks::default();
        for i in 0..LIMIT {
            marks.objective(i as f32);
        }
        let goals = marks.goals;
        assert!(goals.iter().all(Option::is_some));
        marks.walk_from([23., 80., 2.], [45000., 80., 18.]);
        assert_eq!(marks.destination, Some(90.));
        assert_eq!(marks.goals, goals);
        marks.walk_from([3., 2., 1.], [3., 2., 7.]);
        assert_eq!(marks.destination, None);
        marks.walk_from([3., 2., 1.], [f32::NAN, 4., 7.]);
        assert_eq!(marks.destination, None);
    }

    #[test]
    fn looking_never_reveals_a_place_on_the_map() {
        let mut esm = EsmContents::default();
        esm.worldspaces.push(Worldspace { form_id: 1, editor_id: "Est".into(), climate: 0, look: 0, map: None });
        let p = Marker {
            form: 1, world: 1, position: [0., 5.], radius: None, disabled: false, visible: false,
            open: false, kind: 1, arrival: 0, height: 0.,
        };
        esm.markers = vec![
            p,
            Marker { form: 2, position: [50., 0.], ..p },
            Marker { form: 3, position: [0., -60.], visible: true, ..p },
            Marker { form: 4, position: [-10., 0.], ..p },
            Marker { form: 5, world: 2, ..p },
            Marker { form: 6, position: [0., 0.], ..p },
            Marker { form: 7, position: [4.0 * CELL_SIZE, 0.], ..p },
            Marker { form: 8, position: [f32::NAN, 0.], ..p },
        ];
        let known = HashSet::from([2]);
        let places = Landmarks::nearby(&esm, "EST", [0.; 3], &HashSet::from([4]), &known);
        let all: Vec<_> = places.places.into_iter().flatten().map(|p| (p.bearing, p.known)).collect();
        assert_eq!(all, [(0., false), (90., true), (180., true)]);
        assert_eq!(known.len(), 1);
    }

    #[test]
    #[ignore = "nécessite les menus et les textures du jeu"]
    fn installed_compass_points_at_the_landmark() {
        use crate::{game::tile::Library, vfs};
        let vfs = std::sync::Arc::new(vfs::VirtualFileSystem::mount(vfs::installed_data()).unwrap());
        let settings = crate::render::world::game_settings(&vfs);
        let mut tiles = Tiles::new(Library::load(vfs, &settings, Default::default()));
        let root = tiles.load_menu("hud_main_menu.xml").unwrap();
        let health = tiles.find(root, "HitPoints").unwrap();
        let compass = Compass::build(&mut tiles, health).unwrap();
        let icon = compass.icons[0];
        let mut places = Landmarks::default();
        for known in [false, true, false] {
            places.places[0] = Some(Place { bearing: 90.0, distance: 1000.0, known });
            compass.update(&mut tiles, 90.0, &places);
            assert!(tiles.get(icon, "visible").truthy());
            assert!(tiles.num(icon, "filewidth") > 0.0);
            let name = tiles.get(icon, "filename").text().to_lowercase();
            assert_eq!(name.contains("_discovered"), known);
            let left = tiles.num(compass.window, "x") + tiles.num(icon, "x");
            assert_eq!(left + tiles.num(icon, "width") * (19.0 / 64.0), POINTER);
            compass.update(&mut tiles, -90.0, &places);
            assert!(!tiles.get(icon, "visible").truthy());
        }
    }
}
