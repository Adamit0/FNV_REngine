//! Les listes de réglages de StartMenu restent dans le menu principal ou la pause.
//! Les positions, les jauges, les flèches et les boutons proviennent du même XML.

use super::{EsmContents, HotSpot, Rect, TileId, Tiles};
use crate::audio::settings::{Volume, Volumes};
use crate::game::pipboy::{List, Row};

#[cfg(test)]
mod tests;

const TICKS: usize = 20;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Closed,
    Categories,
    Audio,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Open,
    Back,
    Select,
    Move(i32),
    Adjust(i32),
    Set(usize, usize),
    Defaults,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Category,
    Row(usize),
    Arrow(usize, i32),
    Gauge(usize),
    Back,
    Defaults,
}

#[derive(Default)]
pub struct Options {
    pub volumes: Volumes,
    page: Page,
    selected: usize,
    hot: Vec<(Rect, Hit)>,
    hovered: Option<Hit>,
    drag: Option<(usize, Rect)>,
}

impl Options {
    pub fn active(&self) -> bool {
        self.page != Page::Closed
    }

    pub fn editing(&self) -> bool {
        self.page == Page::Audio
    }

    pub fn close(&mut self) {
        self.go(Page::Closed);
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.selected = 0;
        self.hot.clear();
        self.release();
    }

    fn ticks(&self, i: usize) -> usize {
        (Volume::ALL[i].value(self.volumes.current) * TICKS as f32).round() as usize
    }

    pub fn input(&mut self, input: Input) {
        match (self.page, input) {
            (Page::Closed, Input::Open) => self.go(Page::Categories),
            (Page::Categories, Input::Select) => self.go(Page::Audio),
            (Page::Categories, Input::Back) => self.close(),
            (Page::Audio, Input::Back) => self.go(Page::Categories),
            (Page::Audio, Input::Move(n)) => {
                self.selected = (self.selected as i32 + n).rem_euclid(Volume::ALL.len() as i32) as usize;
            }
            (Page::Audio, Input::Adjust(n)) => {
                let tick = (self.ticks(self.selected) as i32 + n).clamp(0, TICKS as i32);
                self.input(Input::Set(self.selected, tick as usize));
            }
            (Page::Audio, Input::Set(i, tick)) if i < Volume::ALL.len() => {
                self.selected = i;
                Volume::ALL[i].set(&mut self.volumes.current, tick.min(TICKS) as f32 / TICKS as f32);
            }
            (Page::Audio, Input::Defaults) => self.volumes.current = self.volumes.defaults,
            _ => {}
        }
    }

    fn hit(&self, pos: [f32; 2]) -> Option<(Rect, Hit)> {
        self.hot.iter().copied().find(|(rect, _)| rect.contains(pos))
    }

    fn at(i: usize, rect: Rect, x: f32) -> Input {
        let fraction = ((x - rect.x) / rect.width.max(1.0)).clamp(0.0, 1.0);
        Input::Set(i, (fraction * TICKS as f32).round() as usize)
    }

    pub fn hover(&mut self, pos: [f32; 2]) -> Option<Input> {
        if let Some((i, rect)) = self.drag {
            return Some(Self::at(i, rect, pos[0]));
        }
        self.hovered = self.hit(pos).map(|(_, hit)| hit);
        if let Some(Hit::Row(i) | Hit::Gauge(i) | Hit::Arrow(i, _)) = self.hovered {
            self.selected = i;
        }
        None
    }

    pub fn click(&mut self, pos: [f32; 2]) -> Option<Input> {
        let (rect, hit) = self.hit(pos)?;
        match hit {
            Hit::Category => Some(Input::Select),
            Hit::Back => Some(Input::Back),
            Hit::Defaults => Some(Input::Defaults),
            Hit::Row(i) => {
                self.selected = i;
                None
            }
            Hit::Arrow(i, delta) => {
                self.selected = i;
                Some(Input::Adjust(delta))
            }
            Hit::Gauge(i) => {
                self.drag = Some((i, rect));
                Some(Self::at(i, rect, pos[0]))
            }
        }
    }

    pub fn release(&mut self) {
        self.drag = None;
        self.hovered = None;
    }
}

pub(super) struct Panel {
    categories: TileId,
    audio: TileId,
    category: TileId,
    list: List,
    rows: Vec<Row>,
    back: TileId,
    defaults: TileId,
    targets: std::collections::HashMap<TileId, Hit>,
}

impl Panel {
    pub(super) fn build(tiles: &mut Tiles, root: TileId, esm: &EsmContents) -> Option<Self> {
        let categories = tiles.find(root, "settings_container")?;
        let audio = tiles.find(root, "options_container")?;
        let back = tiles.find(root, "main_back_button")?;
        let defaults = tiles.find(root, "main_defaults_button")?;
        let category = tiles.instantiate(categories, "lb_item_template")?;
        tiles.set(category, "string", esm.text("sAudio", "Audio").to_uppercase());
        tiles.set(category, "listindex", 0);
        tiles.set(category, "_selected", true);
        tiles.set(category, "_enabled", true);
        tiles.set(back, "string", esm.text("sBack", "Retour"));
        tiles.set(defaults, "string", esm.text("sDefaults", "Par défaut"));
        // Les deux boutons partagent une largeur fixe. Une traduction sur deux
        // lignes empiéterait sur le bouton suivant. Laisser le XML mesurer son texte.
        let width = tiles.num(defaults, "_fixedwidth");
        if width > 0.0 {
            tiles.set(defaults, "_fixedwidth", 0.0);
            let needed = tiles.num(defaults, "width").max(tiles.num(back, "width"));
            tiles.set(defaults, "_fixedwidth", width.max(needed.ceil()));
        }
        // Si la police est plus haute, les marges des deux cibles se recouvrent.
        let spacing = tiles.num(back, "_y") - tiles.num(defaults, "_y");
        let overlap = tiles.num(defaults, "height") - spacing;
        if spacing > 0.0 && overlap > 0.0 {
            let margin = (tiles.num(defaults, "_verbuf") - overlap).max(0.0);
            tiles.set(defaults, "_verbuf", margin);
        }
        let mut list = List::new(tiles, audio, "lb_meter_template");
        let rows: Vec<_> = Volume::ALL
            .into_iter()
            .map(|volume| {
                let (key, fallback) = match volume {
                    Volume::Master => ("sMasterVolume", "Général"),
                    Volume::Music => ("sMusicVolume", "Musique"),
                    Volume::Effects => ("sEffectsVolume", "Effets"),
                    Volume::Speech => ("sVoiceVolume", "Voix"),
                    Volume::Footsteps => ("sFootstepsVolume", "Pas"),
                };
                Row::new(esm.text(key, fallback)).with("user3", TICKS)
            })
            .collect();
        list.fill(tiles, &rows, 0);
        if list.items.len() != rows.len() {
            tiles.remove(category);
            return None;
        }
        let mut targets = std::collections::HashMap::from([
            (back, Hit::Back),
            (defaults, Hit::Defaults),
            (category, Hit::Category),
        ]);
        for (i, &row) in list.items.iter().enumerate() {
            targets.insert(row, Hit::Row(i));
            for (name, hit) in [
                ("lb_meter_hotrect", Hit::Gauge(i)),
                ("lb_meter_left", Hit::Arrow(i, -1)),
                ("lb_meter_right", Hit::Arrow(i, 1)),
            ] {
                if let Some(id) = tiles.find(row, name) {
                    targets.insert(id, hit);
                }
            }
        }
        Some(Self { categories, audio, category, list, rows, back, defaults, targets })
    }

    pub(super) fn update(&mut self, tiles: &mut Tiles, root: TileId, state: &Options) {
        let categories = state.page == Page::Categories;
        for (id, active) in [(self.categories, categories), (self.audio, state.editing())] {
            tiles.set(id, "_alpha", if active { 255.0 } else { 0.0 });
            tiles.set(id, "_enabled", active);
        }
        tiles.set(self.back, "_alpha", if state.active() { 255.0 } else { 0.0 });
        tiles.set(self.back, "target", state.active());
        tiles.set(self.back, "mouseover", state.hovered == Some(Hit::Back));
        tiles.set(self.defaults, "mouseover", state.hovered == Some(Hit::Defaults));
        if categories {
            let height = tiles.num(root, "_item_height");
            tiles.set(self.categories, "height", height);
            tiles.set(self.categories, "_selected_height", height);
            tiles.set(self.categories, "_highlight_y", 0.0);
            tiles.set(self.category, "mouseover", true);
        }
        if state.editing() {
            // Le menu déclare un axe différent par catégorie. user3 est celui du son.
            tiles.set(root, "_center_x", tiles.num(root, "user3"));
            self.list.fill(tiles, &self.rows, state.selected);
            for (i, &row) in self.list.items.iter().enumerate() {
                let n = state.ticks(i);
                tiles.set(row, "user0", n);
                tiles.set(
                    row,
                    "user2",
                    if n == 0 {
                        2
                    } else if n == TICKS {
                        0
                    } else {
                        1
                    },
                );
                tiles.set(row, "_selected", i == state.selected);
                tiles.set(row, "mouseover", i == state.selected);
            }
        }
    }

    pub(super) fn targets(&self, hot: &[HotSpot], state: &mut Options) {
        state.hot.clear();
        state.hot.extend(hot.iter().filter_map(|s| Some((s.rect, *self.targets.get(&s.tile)?))));
    }
}
