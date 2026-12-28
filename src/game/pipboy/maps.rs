//! Le Pip-Boy ne connaît pas tous les lieux du plugin. On les découvre en passant à proximité, et l'on
//! peut alors y revenir d'un bond. `ShowMap` en signale sans y donner accès : leur icône reste creuse.

use std::collections::HashSet;

use super::{EsmContents, TileId, Tiles};
use crate::formats::esm::{CELL_SIZE, map::Marker};

pub mod local;

#[derive(Default)]
pub struct Discoveries {
    pub known: HashSet<u32>,
    /// Ceux où l'on peut voyager : le joueur y est passé, ou un script l'a permis.
    pub visited: HashSet<u32>,
}

impl Discoveries {
    pub fn start(&mut self, esm: &EsmContents, hidden: &mut HashSet<u32>) {
        self.known.clear();
        self.visited.clear();
        hidden.extend(esm.markers.iter().filter(|m| m.disabled).map(|m| m.form));
    }

    pub fn reveal(&mut self, esm: &EsmContents, form: u32, open: bool) {
        if esm.markers.iter().any(|m| m.form == form) {
            self.known.insert(form);
            if open {
                self.visited.insert(form);
            }
        }
    }

    /// Un pas peut traverser plusieurs rayons. Enregistrer tous les lieux, annoncer le plus proche.
    pub fn visit(
        &mut self,
        esm: &EsmContents,
        world: &str,
        hidden: &HashSet<u32>,
        [x, y, _]: [f32; 3],
        mut discovered: impl FnMut(u32),
    ) -> Option<u32> {
        let world = esm.worldspace_by_editor_id(world)?.form_id;
        let mut closest = None;
        let mut best = f32::INFINITY;
        for m in &esm.markers {
            if m.world != world {
                continue;
            }
            // En l'absence de XRDS, retenir une demi-cellule.
            let radius = m.radius.unwrap_or(CELL_SIZE / 2.0);
            let d = (x - m.position[0]).powi(2) + (y - m.position[1]).powi(2);
            if d > radius * radius || !d.is_finite() || hidden.contains(&m.form) {
                continue;
            }
            // Signalé d'avance ou non, un lieu n'est découvert qu'une fois sur place.
            self.known.insert(m.form);
            if self.visited.insert(m.form) {
                discovered(m.form);
                if d < best {
                    closest = Some(m.form);
                    best = d;
                }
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
                places.push(Spot { name: name.clone(), at: uv, form: m.form, icon: icon(m, self.visited.contains(&m.form)) });
            }
        }
        places.sort_by(|a, b| a.name.cmp(&b.name));
        Some(Chart {
            image: map.image.clone(),
            size: map.size,
            title: esm.names.get(&world.form_id).cloned().unwrap_or_default(),
            player: map.project([x, y])?,
            angle: 0.,
            places,
            goals: goals.iter().filter_map(|&at| map.project(at)).collect(),
            destination: None,
            zoom: 1.0,
            center: None,
            dragging: false,
            pointed: None,
            goal: None,
        })
    }
}

/// L'icône d'un lieu : celle de son genre, ou le carré vide de ceux que l'on n'a pas encore atteints.
fn icon(marker: &Marker, visited: bool) -> &'static str {
    if !(visited || marker.open) {
        return r"Interface\Icons\World Map\icon_map_undiscovered.dds";
    }
    match marker.kind {
        1 => r"Interface\Icons\World Map\icon_map_city.dds",
        2 => r"Interface\Icons\World Map\icon_map_settlement.dds",
        3 => r"Interface\Icons\World Map\icon_map_encampment.dds",
        4 => r"Interface\Icons\World Map\icon_map_natural_landmark.dds",
        5 => r"Interface\Icons\World Map\icon_map_cave.dds",
        6 => r"Interface\Icons\World Map\icon_map_factory.dds",
        7 => r"Interface\Icons\World Map\icon_map_monument.dds",
        8 => r"Interface\Icons\World Map\icon_map_military.dds",
        9 => r"Interface\Icons\World Map\icon_map_office.dds",
        10 => r"Interface\Icons\World Map\icon_map_ruins_town.dds",
        11 => r"Interface\Icons\World Map\icon_map_ruins_urban.dds",
        12 => r"Interface\Icons\World Map\icon_map_ruins_sewer.dds",
        13 => r"Interface\Icons\World Map\icon_map_metro.dds",
        14 => r"Interface\Icons\World Map\icon_map_vault.dds",
        _ => r"Interface\Icons\World Map\icon_map_settlement.dds",
    }
}

/// Un lieu nommé de la carte.
pub(super) struct Spot {
    pub name: String,
    /// Dans le plan de l'image, de 0 à 1.
    pub at: [f32; 2],
    /// Le repère où voyager, ou zéro : la carte locale ne montre que des portes.
    pub form: u32,
    pub icon: &'static str,
}

/// La première ligne recentre la carte sur le joueur. Les autres parcourent les lieux connus.
pub struct Chart {
    image: String,
    size: [f32; 2],
    title: String,
    player: [f32; 2],
    angle: f32,
    places: Vec<Spot>,
    /// Les repères de la quête suivie, dans le plan de l'image.
    goals: Vec<[f32; 2]>,
    /// Indice et titre du repère personnel sur la carte du monde.
    destination: Option<(usize, String)>,
    zoom: f32,
    center: Option<[f32; 2]>,
    pub dragging: bool,
    /// Le repère sous la souris ou visé au centre avec le stick droit.
    pub pointed: Option<usize>,
    goal: Option<usize>,
}

impl Chart {
    pub(crate) fn selected_pin(&self, row: usize) -> Option<usize> {
        self.pointed.or_else(|| row.checked_sub(1).filter(|_| self.center.is_none()))
    }

    /// Le lieu désigné sur la carte, sinon celui de la liste. Une porte locale ne permet pas de voyager.
    pub fn chosen(&self, row: usize) -> Option<(&str, u32)> {
        let spot = self.places.get(self.selected_pin(row)?)?;
        Some((spot.name.as_str(), spot.form)).filter(|&(_, form)| form != 0)
    }

    /// Le lacet part de l'est dans le monde. Le curseur part du nord et l'écran va vers le bas.
    pub fn face(&mut self, yaw: f32) {
        self.angle = std::f32::consts::FRAC_PI_2 - yaw;
    }

    pub(crate) fn guide_to(&mut self, form: Option<u32>, reachable: bool) {
        self.destination = form.and_then(|form| {
            let i = self.places.iter().position(|p| p.form != 0 && p.form == form)?;
            let prefix = if reachable { "À pied" } else { "Sans chemin" };
            Some((i, format!("{prefix} · {}", self.places[i].name)))
        });
    }

    pub(super) fn heading(&self, row: usize) -> &str {
        if let Some((i, label)) = &self.destination
            && self.chosen(row).is_none_or(|(_, form)| form == self.places[*i].form)
        {
            return label;
        }
        if let Some(spot) = self.pointed.and_then(|i| self.places.get(i)) {
            return &spot.name;
        }
        let (title, _) = self.focus(row);
        if title.is_empty() { &self.title } else { title }
    }

    pub(super) fn caption<'a>(&'a self, row: usize, esm: &'a EsmContents) -> &'a str {
        if self.goal.is_some() && self.pointed.is_none() {
            esm.text("sCurrentObjective", "Objectif de quête")
        } else {
            self.heading(row)
        }
    }

    /// Un événement au retour du focus peut répéter la position de la souris.
    /// Ne pas désigner un lieu qui vient de passer dessous en cadrant un objectif.
    pub fn allows_hover(&self, moved: bool) -> bool {
        !self.dragging && (moved || self.goal.is_none())
    }

    /// Certains objectifs passent par la même porte. Ne la cadrer qu'une fois par tour.
    pub fn next_goal(&mut self) -> bool {
        if self.dragging {
            return false;
        }
        let n = self.goals.len();
        let start = self.goal.take().filter(|&i| i < n && self.center == Some(self.goals[i])).map_or(0, |i| i + 1);
        let Some(i) = (start..n).chain(0..start).find(|&i| {
            let at = self.goals[i];
            // Le plan local est limité au relevé. Sur la carte du monde, des repères
            // valides peuvent dépasser le fond (voir WorldMap::project).
            (self.image != local::KEY || at.iter().all(|v| (0.0..=1.0).contains(v)))
                && (0..2).all(|a| (at[a] * self.size[a] * 4.).is_finite())
                && !self.goals[..i].contains(&at)
        }) else { return false };
        self.follow();
        self.center = Some(self.goals[i]);
        self.goal = Some(i);
        true
    }

    fn focus(&self, row: usize) -> (&str, [f32; 2]) {
        if let Some(center) = self.center {
            return ("", center);
        }
        match row.checked_sub(1).and_then(|i| self.places.get(i)) {
            Some(spot) => (&spot.name, spot.at),
            None => (&self.title, self.player),
        }
    }

    /// Le repère le plus proche du centre, dans un rayon de douze unités du menu.
    /// Mesurer après mise à l'échelle, même sur une carte rectangulaire.
    fn central_pin(&self) -> Option<usize> {
        let [x, y] = self.center?;
        self.places.iter().enumerate().filter_map(|(i, spot)| {
            let dx = (spot.at[0] - x) * self.size[0] * self.zoom;
            let dy = (spot.at[1] - y) * self.size[1] * self.zoom;
            let d2 = dx * dx + dy * dy;
            (d2 <= 12. * 12.).then_some((i, d2))
        }).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
    }

    pub fn zoom(&mut self, row: usize, amount: f32) {
        if amount.is_finite() {
            let zoom = (self.zoom * 1.25_f32.powf(amount)).clamp(0.25, 4.0);
            if self.zoom != zoom {
                self.zoom = zoom;
                // Ne pas valider un lieu sorti du centre ni en désigner un autre sans mouvement.
                if self.pointed.is_some() && self.pointed != self.central_pin() {
                    // En quittant le repère survolé, garder le cadre sans
                    // réactiver une autre destination choisie à la liste.
                    if self.center.is_none() && row > 0 && self.pointed != Some(row - 1) {
                        self.center = Some(self.focus(row).1);
                    }
                    self.pointed = None;
                }
            }
        }
    }

    pub fn follow(&mut self) {
        self.dragging = false;
        self.pointed = None;
        self.goal = None;
        self.center = None;
    }

    pub fn drag(&mut self, row: usize, delta: [f32; 2]) {
        if self.dragging {
            self.pan(row, delta);
        }
    }

    /// Décaler la carte, au clic maintenu ou au stick droit.
    pub fn pan(&mut self, row: usize, delta: [f32; 2]) {
        if delta.iter().all(|d| d.is_finite()) {
            self.goal = None;
            let (_, pos) = self.focus(row);
            self.center = Some(std::array::from_fn(|i| {
                let next = pos[i] - delta[i] / (self.size[i] * self.zoom);
                next.clamp(0.0_f32.min(pos[i]), 1.0_f32.max(pos[i]))
            }));
            // Le déplacement annule le dernier survol. Seul le stick vise le centre.
            self.pointed = if self.dragging { None } else { self.central_pin() };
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
    destination: Option<TileId>,
    local: bool,
}

impl Panel {
    pub(super) fn local() -> Self {
        Self { local: true, ..Self::default() }
    }

    /// Le lieu dont cette tuile est l'icône.
    pub(super) fn pin(&self, tile: TileId) -> Option<usize> {
        self.pins.iter().position(|&pin| pin == tile)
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
            // Le gabarit ne se laisse pas viser : le jeu appelait lui-même son clic.
            tiles.set(id, "target", !self.local);
            if self.local {
                tiles.set(id, "zoom", 0.0);
            }
        }
        for (i, &id) in self.pins.iter().enumerate() {
            tiles.set(id, "visible", i < chart.places.len());
            if let Some(Spot { name, at: [u, v], icon, .. }) = chart.places.get(i) {
                tiles.set(id, "filename", *icon);
                tiles.set(id, "_markerindex", i);
                tiles.set(id, "_locationname", name.as_str());
                tiles.set(id, "_selected", chart.selected_pin(row) == Some(i));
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
        // Conserver l'icône du lieu en dessous, même pour un repère non visité.
        if self.destination.is_none() && chart.destination.is_some() {
            self.destination = tiles.instantiate(parent, "WorldMapQuestMarkerTemplate");
            if let Some(id) = self.destination {
                tiles.set(id, "filename", r"Interface\HUD\glow_hud_compass_pc_marker.dds");
                // Garder le centre du lieu et dépasser la flèche d'une quête au même endroit.
                tiles.set(id, "width", 60.);
                tiles.set(id, "target", false);
            }
        }
        if let Some(id) = self.destination {
            tiles.set(id, "visible", chart.destination.is_some());
            if let Some((i, _)) = &chart.destination {
                let [u, v] = chart.places[*i].at;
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
    fn choosing_to_walk_keeps_the_quest_and_the_fast_travel_target_separate() {
        let mut app = crate::App::new(crate::Options::default());
        app.world_loaded = true;
        app.menu.go_to(crate::Screen::Pipboy);
        app.menu.next_pipboy_tab(-1);
        app.menu.open_sub_tab(1);
        let mut chart = chart_for_the_stick();
        chart.goals.push([0.3, 0.6]);
        chart.pointed = Some(1);
        app.menu.chart = Some(chart);
        let before = app.scene.sky.days();
        let followed = app.followed_quest();
        assert!(app.voyage_key(crate::KeyCode::KeyR));
        assert_eq!(app.guide.destination, Some(8));
        assert!(app.menu.ask.is_none());
        let chart = app.menu.chart.as_ref().unwrap();
        assert_eq!(chart.heading(0), "Sans chemin · B");
        assert_eq!(chart.chosen(0), Some(("B", 8)));
        assert_eq!(chart.goals, [[0.3, 0.6]]);
        app.menu.chart.as_mut().unwrap().follow();
        assert!(app.voyage_key(crate::KeyCode::KeyR));
        assert_eq!(app.guide.destination, Some(8), "rien de visé");
        app.menu.chart.as_mut().unwrap().pointed = Some(1);
        app.menu.ask = Some((8, Default::default()));
        assert!(app.voyage_key(crate::KeyCode::KeyR));
        assert_eq!(app.guide.destination, Some(8));
        app.menu.ask = None;
        assert!(app.voyage_key(crate::KeyCode::KeyR));
        assert_eq!(app.guide.destination, None);
        assert_eq!(app.menu.chart.as_ref().unwrap().heading(0), "B");
        assert_eq!(app.scene.sky.days(), before);
        assert_eq!(app.followed_quest(), followed);
    }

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
            open: false,
            kind: 2,
            arrival: 0,
            height: 0.,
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
        let mut credited = Vec::new();
        assert_eq!(found.visit(&esm, "TEST", &hidden, [0.; 3], |id| credited.push(id)), Some(14));
        assert_eq!(found.known, HashSet::from([10, 14]));
        assert_eq!(found.visit(&esm, "test", &hidden, [0.; 3], |id| credited.push(id)), None);
        hidden.remove(&12);
        assert_eq!(found.visit(&esm, "test", &hidden, [0.; 3], |id| credited.push(id)), Some(12));
        assert_eq!(credited, [10, 14, 12]);
        found.reveal(&esm, 13, false);
        found.reveal(&esm, 99, true);
        assert_eq!(found.known, HashSet::from([10, 12, 13, 14]));
        assert_eq!(found.visited, HashSet::from([10, 12, 14]), "signalé n'est pas découvert");
        found.start(&esm, &mut hidden);
        assert!(found.known.is_empty() && hidden.contains(&12));
    }

    #[test]
    fn cycling_goals_keeps_the_zoom_and_never_targets_a_place() {
        let mut app = crate::App::new(crate::Options::default());
        app.world_loaded = true;
        app.menu.go_to(crate::Screen::Pipboy);
        app.menu.next_pipboy_tab(-1);
        app.menu.open_sub_tab(1);
        let mut chart = chart_for_the_stick();
        let door = chart.places[0].at;
        let other = [0.8, 0.15];
        chart.goals = vec![door, other, door];
        chart.zoom = 2.;
        chart.pointed = Some(1);
        app.menu.chart = Some(chart);
        for at in [door, other, door, other] {
            assert!(app.voyage_key(crate::KeyCode::End));
            let chart = app.menu.chart.as_ref().unwrap();
            assert_eq!(chart.focus(1).1, at);
            assert!(!chart.allows_hover(false));
            assert!(chart.allows_hover(true));
            assert_eq!(chart.zoom, 2.);
            assert_eq!(chart.chosen(1), None);
            assert!(!app.consider_travel());
        }
        let chart = app.menu.chart.as_mut().unwrap();
        chart.image = local::KEY.into();
        chart.goals = vec![[1.5, 0.2]];
        app.voyage_key(crate::KeyCode::End);
        assert_eq!(app.menu.chart.as_ref().unwrap().focus(1).1, other);
    }

    fn chart_for_the_stick() -> Chart {
        Chart {
            title: "Carte".into(),
            image: String::new(),
            size: [1024., 512.],
            zoom: 1.,
            player: [0.25, 0.5],
            angle: 0.,
            places: vec![
                Spot { name: "A".into(), at: [0.515625, 0.5], form: 7, icon: "" },
                Spot { name: "B".into(), at: [0.5, 0.5234375], form: 8, icon: "" },
            ],
            goals: Vec::new(),
            destination: None,
            center: None,
            dragging: false,
            pointed: None,
            goal: None,
        }
    }

    #[test]
    fn the_right_stick_selects_the_closest_pin_in_menu_units() {
        let mut chart = chart_for_the_stick();
        chart.pan(0, [-256., 0.]);
        // A est à 16 unités, B à 12 malgré son plus grand écart dans l'image normalisée.
        assert_eq!(chart.heading(0), "B");
        assert_eq!(chart.chosen(0), Some(("B", 8)));
        chart.zoom(0, 1.);
        assert_eq!(chart.chosen(1), None, "B est maintenant à 15 unités");
        chart.pan(1, [0., -15.]);
        assert_eq!(chart.chosen(1), Some(("B", 8)));
        chart.follow();
        assert_eq!(chart.chosen(1), Some(("A", 7)));
        assert_eq!(chart.chosen(0), None);
    }

    #[test]
    fn closing_a_travel_question_cannot_click_the_pin_behind_it() {
        use crate::game::{menu::Interface, pipboy::Hit, tile::Library};
        let mut files = Library::default();
        files.add_file("map_menu.xml", br#"<menu name="MapMenu">
            <rect name="mm_worldmap_clipwindow"><width>1024</width><height>768</height>
                <image name="mm_worldmap_parentimage"><locus>1</locus></image>
            </rect>
            <template name="MapMarkerTemplate"><image name="pin">
                <x>244</x><y>244</y><width>24</width><height>24</height>
            </image></template>
        </menu>"#);
        let mut app = crate::App::new(crate::Options::default());
        app.menu.attach(Interface::new(Tiles::new(files), Default::default(), &app.game_data));
        app.menu.go_to(crate::Screen::Pipboy);
        app.menu.next_pipboy_tab(-1);
        app.menu.open_sub_tab(1);
        let mut chart = chart_for_the_stick();
        chart.places.truncate(1);
        app.menu.chart = Some(chart);
        let draw = |a: &mut crate::App| {
            a.menu.draw(&mut Default::default(), (1024, 768), &a.game_data, &a.character, None, &Default::default());
        };
        let centre = [640., 480.];
        draw(&mut app);
        assert_eq!(app.menu.pipboy_at(centre), Some(Hit::Place(0)));
        app.menu.ask = Some((7, Default::default()));
        draw(&mut app);
        assert!(app.voyage_key(crate::KeyCode::Escape));
        assert_eq!(app.menu.pipboy_at(centre), None);
        draw(&mut app);
        assert_eq!(app.menu.pipboy_at(centre), Some(Hit::Place(0)));
    }

    #[test]
    fn a_stick_pan_cancels_the_old_hover_and_never_travels_to_a_local_door() {
        let mut chart = chart_for_the_stick();
        chart.pointed = Some(0);
        chart.pan(0, [-768., 0.]);
        assert_eq!(chart.chosen(1), None, "le dernier lieu survolé est hors du cadre");
        assert_eq!(chart.heading(1), "Carte");
        chart.dragging = true;
        chart.drag(1, [512., 0.]);
        assert_eq!(chart.chosen(1), None, "la souris ne vise pas le centre");
        chart.follow();
        chart.places[1].form = 0;
        chart.pan(0, [-256., 0.]);
        assert_eq!(chart.heading(0), "B");
        assert_eq!(chart.chosen(1), None);
    }

    #[test]
    fn a_zoom_before_the_first_pan_does_not_confirm_a_stale_hover() {
        let mut chart = chart_for_the_stick();
        chart.pointed = Some(0);
        assert_eq!(chart.chosen(0), Some(("A", 7)));
        chart.zoom(0, 1.);
        assert_eq!(chart.chosen(0), None);
    }

    #[test]
    fn zooming_over_a_different_pin_never_falls_back_to_the_list() {
        let mut chart = chart_for_the_stick();
        chart.pointed = Some(1);
        assert_eq!(chart.chosen(1), Some(("B", 8)));
        chart.zoom(1, 1.);
        assert_eq!(chart.focus(1).1, chart.places[0].at);
        assert_eq!(chart.chosen(1), None);
        chart.follow();
        assert_eq!(chart.chosen(1), Some(("A", 7)));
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
            places: vec![Spot { name: "A".into(), at: [0.5, 0.5], form: 7, icon: "" }],
            goals: Vec::new(),
            destination: None,
            center: None,
            dragging: true,
            pointed: None,
            goal: None,
        };
        assert_eq!(chart.chosen(1), Some(("A", 7)));
        chart.drag(1, [200., -100.]);
        chart.zoom(1, 100.);
        assert_eq!(chart.zoom, 4.);
        assert_eq!(chart.focus(1).1, [0.25, 0.75]);
        assert_eq!(chart.chosen(1), None, "une carte déplacée ne désigne plus la liste");
        chart.drag(1, [8000., -8000.]);
        assert_eq!(chart.focus(1).1, [0., 1.]);
        chart.follow();
        assert_eq!(chart.focus(1), ("A", [0.5, 0.5]));
        assert_eq!(chart.focus(0).1, chart.player);
        chart.drag(1, [800., -400.]);
        assert_eq!(chart.focus(1).1, [0.5, 0.5]);
        chart.pan(1, [800., -400.]);
        assert_eq!(chart.focus(1).1, [0.25, 0.75]);
        assert!(!chart.dragging);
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
        found.reveal(&esm, marker.form, true);
        let mut chart = found.world_map(&esm, &world.editor_id, &hidden, [x, y, 0.], &[[x, y]]).unwrap();
        assert_eq!(chart.places.len(), before.places.len() + 1);
        let mut panel = Panel::default();
        chart.face(0.);
        panel.update(&mut tiles, root, Some(&chart), 1);
        let cursor = tiles.find(root, "mm_worldmapcursor").unwrap();
        assert_eq!(tiles.num(cursor, "rotateangle"), std::f32::consts::FRAC_PI_2);
        let pin = panel.pins[0];
        assert!(tiles.get(pin, "_selected").truthy());
        assert_eq!(tiles.num(pin, "_x"), chart.places[0].at[0]);
        assert_eq!([tiles.num(panel.goals[0], "_x"), tiles.num(panel.goals[0], "width")], [chart.player[0], GOAL]);
        let caption = tiles.find(root, "mm_highlightlocationname").unwrap();
        assert!(tiles.get(caption, "string").text().is_empty());
        panel.update(&mut tiles, root, Some(&before), 0);
        assert!(!tiles.get(*panel.pins.last().unwrap(), "visible").truthy());
        assert!(!tiles.get(panel.goals[0], "visible").truthy());
    }
}
