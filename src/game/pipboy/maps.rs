//! Le Pip-Boy ne connaît pas tous les lieux du plugin. On y accède en passant à proximité
//! ou par ShowMap, sans accorder pour autant le voyage rapide.

use std::collections::HashSet;

use super::{EsmContents, TileId, Tiles};
use crate::formats::esm::CELL_SIZE;

pub mod local;

#[derive(Default)]
pub struct Discoveries {
    pub known: HashSet<u32>,
}

impl Discoveries {
    pub fn start(&mut self, esm: &EsmContents, hidden: &mut HashSet<u32>) {
        self.known.clear();
        hidden.extend(esm.markers.iter().filter(|m| m.disabled).map(|m| m.form));
    }

    pub fn reveal(&mut self, esm: &EsmContents, form: u32) {
        if esm.markers.iter().any(|m| m.form == form) {
            self.known.insert(form);
        }
    }

    /// Un pas peut traverser plusieurs rayons. Enregistrer tous les lieux, annoncer le plus proche.
    pub fn visit(
        &mut self,
        esm: &EsmContents,
        world: &str,
        hidden: &HashSet<u32>,
        [x, y, _]: [f32; 3],
    ) -> Option<u32> {
        let world = esm.worldspace_by_editor_id(world)?.form_id;
        let mut closest = None;
        let mut best = f32::INFINITY;
        for m in &esm.markers {
            if m.world != world || m.visible {
                continue;
            }
            // En l'absence de XRDS, retenir une demi-cellule.
            let radius = m.radius.unwrap_or(CELL_SIZE / 2.0);
            let d = (x - m.position[0]).powi(2) + (y - m.position[1]).powi(2);
            if d > radius * radius || !d.is_finite() || hidden.contains(&m.form) {
                continue;
            }
            if self.known.insert(m.form) && d < best {
                closest = Some(m.form);
                best = d;
            }
        }
        closest
    }

    pub fn world_map(
        &self,
        esm: &EsmContents,
        world: &str,
        hidden: &HashSet<u32>,
        [x, y, _]: [f32; 3],
        goals: &[[f32; 2]],
    ) -> Option<Chart> {
        let world = esm.worldspace_by_editor_id(world)?;
        let map = world.map.as_ref()?;
        let mut places = Vec::new();
        for m in &esm.markers {
            if m.world != world.form_id
                || hidden.contains(&m.form)
                || !(m.visible || self.known.contains(&m.form))
            {
                continue;
            }
            if let (Some(name), Some(uv)) = (esm.names.get(&m.form), map.project(m.position)) {
                places.push((name.clone(), uv));
            }
        }
        places.sort_by(|a, b| a.0.cmp(&b.0));
        Some(Chart {
            image: map.image.clone(),
            size: map.size,
            title: esm.names.get(&world.form_id).cloned().unwrap_or_default(),
            player: map.project([x, y])?,
            angle: 0.,
            places,
            goals: goals.iter().filter_map(|&at| map.project(at)).collect(),
            zoom: 1.0,
            center: None,
            dragging: false,
        })
    }
}

/// La première ligne recentre la carte sur le joueur. Les autres parcourent les lieux connus.
pub struct Chart {
    image: String,
    size: [f32; 2],
    title: String,
    player: [f32; 2],
    angle: f32,
    places: Vec<(String, [f32; 2])>,
    /// Les repères de la quête suivie, dans le plan de l'image.
    goals: Vec<[f32; 2]>,
    zoom: f32,
    center: Option<[f32; 2]>,
    pub dragging: bool,
}

impl Chart {
    /// Le lacet part de l'est dans le monde. Le curseur part du nord et l'écran va vers le bas.
    pub fn face(&mut self, yaw: f32) {
        self.angle = std::f32::consts::FRAC_PI_2 - yaw;
    }

    pub(super) fn heading(&self, row: usize) -> &str {
        let (title, _) = self.focus(row);
        if title.is_empty() { &self.title } else { title }
    }

    fn focus(&self, row: usize) -> (&str, [f32; 2]) {
        if let Some(center) = self.center {
            return ("", center);
        }
        match row.checked_sub(1).and_then(|i| self.places.get(i)) {
            Some((name, pos)) => (name, *pos),
            None => (&self.title, self.player),
        }
    }

    pub fn zoom(&mut self, amount: f32) {
        if amount.is_finite() {
            self.zoom = (self.zoom * 1.25_f32.powf(amount)).clamp(0.25, 4.0);
        }
    }

    pub fn follow(&mut self) {
        self.dragging = false;
        self.center = None;
    }

    pub fn drag(&mut self, row: usize, delta: [f32; 2]) {
        if self.dragging && delta.iter().all(|d| d.is_finite()) {
            let (_, pos) = self.focus(row);
            self.center = Some(std::array::from_fn(|i| {
                let next = pos[i] - delta[i] / (self.size[i] * self.zoom);
                next.clamp(0.0_f32.min(pos[i]), 1.0_f32.max(pos[i]))
            }));
        }
    }
}

/// Largeur d'un repère de quête, dans l'unité des menus : une fois et demie celle d'un lieu choisi.
const GOAL: f32 = 45.0;

/// Réutiliser les instances du gabarit, y compris en revenant d'une autre page du Pip-Boy.
#[derive(Default)]
pub(super) struct Panel {
    pins: Vec<TileId>,
    goals: Vec<TileId>,
    local: bool,
}

impl Panel {
    pub(super) fn local() -> Self {
        Self { local: true, ..Self::default() }
    }

    pub(super) fn update(
        &mut self,
        tiles: &mut Tiles,
        root: TileId,
        chart: Option<&Chart>,
        row: usize,
    ) -> usize {
        let (image, frame, arrow) = if self.local {
            ("mm_localmap_parentimage", "mm_localmap_clipwindow", "mm_localmapcursor")
        } else {
            ("mm_worldmap_parentimage", "mm_worldmap_clipwindow", "mm_worldmapcursor")
        };
        let Some(parent) = tiles.find(root, image) else { return 0 };
        let Some(window) = tiles.find(root, frame) else { return 0 };
        let cursor = tiles.find(root, arrow);
        let highlight = tiles.find(root, "mm_maphighlightbox");
        for id in [Some(parent), cursor].into_iter().flatten() {
            tiles.set(id, "visible", chart.is_some());
        }
        if let Some(label) = highlight {
            // Le titre est déjà dans le cartouche. Sans chaîne le XML afficherait le nombre 0.
            tiles.set(label, "_title", "");
            tiles.set(label, "visible", chart.is_some_and(|c| c.center.is_none() && row > 0 && !c.places.is_empty()));
        }
        let Some(chart) = chart else { return 0 };
        let row = row.min(chart.places.len());
        let (_, focus) = chart.focus(row);
        tiles.set(parent, "filename", chart.image.as_str());
        // filewidth et fileheight reflètent le DDS, dont la résolution peut varier.
        // Le cadre et les repères du jeu se mesurent, eux, dans les dimensions de MNAM.
        tiles.set(parent, "width", chart.size[0] * chart.zoom);
        tiles.set(parent, "height", chart.size[1] * chart.zoom);
        tiles.set(parent, "zoom", 0.0);
        tiles.set(parent, "user0", 18.0);
        tiles.set(parent, "user2", 24.0);
        for (axis, dim, pos) in [("x", "width", focus[0]), ("y", "height", focus[1])] {
            let offset = tiles.num(window, dim) / 2.0 - pos * tiles.num(parent, dim);
            tiles.set(parent, axis, offset);
        }
        if let Some(id) = cursor {
            tiles.set(id, "_x", chart.player[0]);
            tiles.set(id, "_y", chart.player[1]);
            tiles.set(id, "rotateangle", chart.angle);
            tiles.set(id, "zoom", 0.0);
        }
        while self.pins.len() < chart.places.len() {
            let Some(id) = tiles.instantiate(parent, "MapMarkerTemplate") else { break };
            self.pins.push(id);
            tiles.set(id, "filename", r"Interface\Worldmap\waypoint_node.dds");
            tiles.set(id, "zoom", 0.0);
            tiles.set(id, "user0", false);
        }
        for (i, &id) in self.pins.iter().enumerate() {
            tiles.set(id, "visible", i < chart.places.len());
            if let Some((name, [u, v])) = chart.places.get(i) {
                tiles.set(id, "_markerindex", i);
                tiles.set(id, "_locationname", name.as_str());
                tiles.set(id, "_selected", chart.center.is_none() && i + 1 == row);
                tiles.set(id, "_x", *u);
                tiles.set(id, "_y", *v);
            }
        }
        // Les repères de quête du jeu, un gabarit par carte : celui de la carte locale reste au bord du cadre.
        tiles.set(parent, "user1", GOAL);
        let template = if self.local { "LocalMapQuestMarkerTemplate" } else { "WorldMapQuestMarkerTemplate" };
        while self.goals.len() < chart.goals.len() {
            let Some(id) = tiles.instantiate(parent, template) else { break };
            self.goals.push(id);
            tiles.set(id, "filename", r"Interface\HUD\glow_hud_compass_objective_marker.dds");
        }
        for (i, &id) in self.goals.iter().enumerate() {
            tiles.set(id, "visible", i < chart.goals.len());
            if let Some(&[u, v]) = chart.goals.get(i) {
                tiles.set(id, "_x", u);
                tiles.set(id, "_y", v);
            }
        }
        chart.places.len() + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Worldspace, map::Marker};

    #[test]
    fn discovery_respects_radius_world_and_enable_state() {
        let mut esm = EsmContents::default();
        esm.worldspaces.push(Worldspace { form_id: 1, editor_id: "Test".into(), climate: 0, look: 0, map: None });
        let marker = Marker {
            form: 10,
            world: 1,
            position: [3., 4.],
            radius: Some(5.),
            visible: false,
            disabled: false,
        };
        esm.markers = vec![
            marker,
            Marker { form: 11, world: 2, ..marker },
            Marker { form: 12, disabled: true, ..marker },
            Marker { form: 13, radius: Some(4.), ..marker },
            Marker { form: 14, radius: None, position: [1., 0.], ..marker },
        ];
        let mut found = Discoveries::default();
        let mut hidden = HashSet::new();
        found.start(&esm, &mut hidden);
        assert_eq!(found.visit(&esm, "TEST", &hidden, [0.; 3]), Some(14));
        assert_eq!(found.known, HashSet::from([10, 14]));
        assert_eq!(found.visit(&esm, "test", &hidden, [0.; 3]), None);
        hidden.remove(&12);
        assert_eq!(found.visit(&esm, "test", &hidden, [0.; 3]), Some(12));
        found.reveal(&esm, 13);
        found.reveal(&esm, 99);
        assert_eq!(found.known, HashSet::from([10, 12, 13, 14]));
        found.start(&esm, &mut hidden);
        assert!(found.known.is_empty() && hidden.contains(&12));
    }

    #[test]
    fn drag_and_zoom_keep_the_focus_in_map_coordinates() {
        let mut chart = Chart {
            title: String::new(),
            image: String::new(),
            size: [800., 400.],
            zoom: 1.,
            player: [0., 0.],
            angle: 0.,
            places: vec![("A".into(), [0.5, 0.5])],
            goals: Vec::new(),
            center: None,
            dragging: true,
        };
        chart.drag(1, [200., -100.]);
        chart.zoom(100.);
        assert_eq!(chart.zoom, 4.);
        assert_eq!(chart.focus(1).1, [0.25, 0.75]);
        chart.drag(1, [8000., -8000.]);
        assert_eq!(chart.focus(1).1, [0., 1.]);
        chart.follow();
        assert_eq!(chart.focus(1), ("A", [0.5, 0.5]));
        assert_eq!(chart.focus(0).1, chart.player);
    }

    #[test]
    #[ignore = "lit le plugin et les menus du jeu dans FNV_DATA"]
    fn installed_world_map() {
        use crate::{formats::esm, game::tile::Library, vfs};
        let data =
            std::env::var_os("FNV_DATA").map(std::path::PathBuf::from).unwrap_or_else(vfs::default_data_path);
        let vfs = std::sync::Arc::new(vfs::VirtualFileSystem::mount(data).unwrap());
        let esm = esm::load_groups(&vfs.data_path().join(crate::DEFAULT_ESM), Some(&[b"WRLD"])).unwrap();
        let settings = crate::render::world::game_settings(&vfs);
        let mut tiles = Tiles::new(Library::load(vfs, &settings, esm.texts.clone()));
        let root = tiles.load_menu("map_menu.xml").unwrap();
        let world = esm.worldspace_by_editor_id("WastelandNV").unwrap();
        let mut hidden = HashSet::new();
        let mut found = Discoveries::default();
        found.start(&esm, &mut hidden);
        let marker =
            esm.markers.iter().find(|m| m.world == world.form_id && !m.disabled && !m.visible).unwrap();
        let [x, y] = marker.position;
        let before = found.world_map(&esm, &world.editor_id, &hidden, [x, y, 0.], &[]).unwrap();
        found.reveal(&esm, marker.form);
        let mut chart = found.world_map(&esm, &world.editor_id, &hidden, [x, y, 0.], &[[x, y]]).unwrap();
        assert_eq!(chart.places.len(), before.places.len() + 1);
        let mut panel = Panel::default();
        chart.face(0.);
        panel.update(&mut tiles, root, Some(&chart), 1);
        let cursor = tiles.find(root, "mm_worldmapcursor").unwrap();
        assert_eq!(tiles.num(cursor, "rotateangle"), std::f32::consts::FRAC_PI_2);
        let pin = panel.pins[0];
        assert!(tiles.get(pin, "_selected").truthy());
        assert_eq!(tiles.num(pin, "_x"), chart.places[0].1[0]);
        assert_eq!([tiles.num(panel.goals[0], "_x"), tiles.num(panel.goals[0], "width")], [chart.player[0], GOAL]);
        let caption = tiles.find(root, "mm_highlightlocationname").unwrap();
        assert!(tiles.get(caption, "string").text().is_empty());
        panel.update(&mut tiles, root, Some(&before), 0);
        assert!(!tiles.get(*panel.pins.last().unwrap(), "visible").truthy());
        assert!(!tiles.get(panel.goals[0], "visible").truthy());
    }
}
