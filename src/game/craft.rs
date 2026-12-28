//! L'établi, le feu de camp, la presse à munitions : l'écran des recettes du jeu (`recipe_menu.xml`).
//!
//! À gauche les recettes connues, par rayon ; à droite la compétence et les ingrédients de celle que l'on
//! regarde. [`Bench`] ne touche à rien : l'application compte ce que porte le joueur et fait l'échange.

use std::collections::BTreeMap;

use super::character::SKILLS;
use super::container::{ASK_ABOVE, Quantity, QuantityHit};
use super::pipboy::{self, List, Row};
use super::tile::{Button, Placement, SystemColors, TileId, Tiles};
use crate::formats::esm::EsmContents;
use crate::growth::skill_rank;
use crate::render::ui::{DrawList, Rect};

/// Les zones de la souris : les recettes dès 0, puis les boutons.
const MAKE: usize = 20_000;
const EXIT: usize = 20_001;
const BEFORE: usize = 20_002;
const AFTER: usize = 20_003;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wish {
    Nothing,
    /// Faire cette recette tant de fois.
    Make { recipe: u32, times: i32 },
    /// Il manque quelque chose.
    Refused,
    Close,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    form: u32,
    name: String,
    shelf: u32,
    /// Combien de fois on peut la faire avec ce que l'on porte ; zéro si la compétence manque.
    times: i32,
}

pub struct Bench {
    /// L'endroit (`RCCT`) : c'est lui qui dit quelles recettes s'y font.
    place: u32,
    /// Les recettes connues, dans l'ordre de leur nom.
    known: Vec<Entry>,
    /// Les rayons qui ne sont pas vides, dans l'ordre de leur nom.
    shelves: Vec<(u32, String)>,
    /// Le rayon regardé ; aucun, toutes les recettes.
    shelf: Option<usize>,
    selected: usize,
    hovering: bool,
    amount: Option<i32>,
    /// Ce que porte le joueur et ce qu'il sait faire, au dernier compte.
    bag: BTreeMap<u32, i32>,
    skills: [u8; 13],
}

impl Bench {
    /// `known` : les recettes que le joueur connaît, parmi celles qui se font ici.
    pub fn new(esm: &EsmContents, place: u32, known: &[u32]) -> Self {
        let mut entries: Vec<Entry> = known
            .iter()
            .filter_map(|form| {
                let recipe = esm.recipes.get(form)?;
                Some(Entry { form: *form, name: recipe.name.clone(), shelf: recipe.shelf, times: 0 })
            })
            .collect();
        entries.sort_by_cached_key(|e| (e.name.to_lowercase(), e.form));
        let mut shelves: Vec<(u32, String)> = Vec::new();
        for shelf in entries.iter().map(|e| e.shelf) {
            if let Some(name) = esm.names.get(&shelf).filter(|_| shelves.iter().all(|(known, _)| *known != shelf)) {
                shelves.push((shelf, name.clone()));
            }
        }
        shelves.sort_by_key(|(_, name)| name.to_lowercase());
        Self { place, known: entries, shelves, shelf: None, selected: 0, hovering: false, amount: None, bag: BTreeMap::new(), skills: [0; 13] }
    }

    /// Recompte ce que l'on peut faire.
    pub fn refresh(&mut self, esm: &EsmContents, bag: BTreeMap<u32, i32>, skills: [u8; 13]) {
        for entry in &mut self.known {
            let Some(recipe) = esm.recipes.get(&entry.form) else { continue };
            let able = recipe.skill.is_none_or(|(skill, level)| level_of(&skills, skill) >= level);
            let enough = recipe.needs.iter().map(|(item, n)| bag.get(item).copied().unwrap_or(0) / n).min();
            entry.times = if able { enough.unwrap_or(1) } else { 0 };
        }
        (self.bag, self.skills) = (bag, skills);
    }

    fn rows(&self) -> impl Iterator<Item = &Entry> {
        let shelf = self.shelf.and_then(|i| self.shelves.get(i)).map(|(form, _)| *form);
        self.known.iter().filter(move |e| shelf.is_none_or(|shelf| e.shelf == shelf))
    }

    fn entry(&self) -> Option<&Entry> {
        self.rows().nth(self.selected)
    }

    pub(crate) fn choosing_quantity(&self) -> bool {
        self.amount.is_some()
    }

    /// Haut et bas : la recette, ou la quantité par dizaines.
    pub fn step(&mut self, delta: i32) {
        if self.amount.is_some() {
            return self.adjust(-delta * 10);
        }
        self.hovering = false;
        let last = self.rows().count().saturating_sub(1) as i32;
        self.selected = (self.selected as i32 + delta).clamp(0, last) as usize;
    }

    /// Gauche et droite : le rayon, ou la quantité à l'unité.
    pub fn turn(&mut self, delta: i32) {
        if self.amount.is_some() {
            return self.adjust(delta);
        }
        self.hovering = false;
        let around = self.shelves.len() as i32 + 1;
        let at = (self.shelf.map_or(0, |i| i as i32 + 1) + delta).rem_euclid(around);
        self.shelf = (at > 0).then(|| at as usize - 1);
        self.selected = 0;
    }

    fn adjust(&mut self, delta: i32) {
        let most = self.entry().map_or(1, |e| e.times);
        if let Some(amount) = &mut self.amount {
            *amount = (*amount + delta).clamp(1, most.max(1));
        }
    }

    pub fn confirm(&mut self) -> Wish {
        let Some(&Entry { form, times, .. }) = self.entry() else { return Wish::Nothing };
        if times < 1 {
            return Wish::Refused;
        }
        let times = match self.amount.take() {
            Some(amount) => amount,
            // Une seule d'abord : on ne vide pas son sac de poudre d'une touche de trop.
            None if times > ASK_ABOVE => {
                self.amount = Some(1);
                return Wish::Nothing;
            }
            None => 1,
        };
        Wish::Make { recipe: form, times }
    }

    pub fn back(&mut self) -> Wish {
        match self.amount.take() {
            Some(_) => Wish::Nothing,
            None => Wish::Close,
        }
    }

    pub fn hover(&mut self, hit: usize) {
        if self.amount.is_none() && hit < self.rows().count() {
            self.selected = hit;
            self.hovering = true;
        }
    }

    pub fn click(&mut self, hit: usize) -> Wish {
        match (hit, QuantityHit::of(hit)) {
            // L'écran des quantités a la main tant qu'il est ouvert, et ses codes recouvrent les nôtres.
            (_, Some(QuantityHit::Adjust(delta))) if self.amount.is_some() => self.adjust(delta),
            (_, Some(QuantityHit::Accept)) if self.amount.is_some() => return self.confirm(),
            (_, Some(QuantityHit::Cancel)) if self.amount.is_some() => return self.back(),
            _ if self.amount.is_some() => {}
            (MAKE, _) => return self.confirm(),
            (EXIT, _) => return self.back(),
            (BEFORE, _) => self.turn(-1),
            (AFTER, _) => self.turn(1),
            _ => {
                self.hover(hit);
                return self.confirm();
            }
        }
        Wish::Nothing
    }
}

fn level_of(skills: &[u8; 13], skill: u32) -> u32 {
    skill_rank(skill).map_or(0, |i| u32::from(skills[i]))
}

/// L'écran, chargé une fois.
pub struct Panel {
    root: TileId,
    recipes: List,
    needs: List,
    title: TileId,
    place: TileId,
    skill: TileId,
    arrows: [TileId; 2],
    make: TileId,
    exit: TileId,
    data: Option<TileId>,
    icon: Option<TileId>,
    quantity: Option<Quantity>,
}

impl Panel {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let root = tiles.load_menu("recipe_menu.xml")?;
        // Le titre et la liste des ingrédients portent le même nom : c'est leur numéro qui les distingue.
        let half = tiles.find(root, "rm_containerrect")?;
        let needs = tiles.children(half).iter().copied().find(|&tile| tiles.num(tile, "id") == 6.0)?;
        let list = |tile: TileId| List::new(tiles, tile, "RM_list_template");
        Some(Self {
            recipes: list(tiles.find(root, "rm_items_inventorylist")?),
            needs: list(needs),
            title: tiles.find(root, "rm_itemstitle")?,
            place: tiles.find(root, "rm_madeatvariable")?,
            skill: tiles.find(root, "rm_skillrequirement")?,
            arrows: [tiles.find(root, "rm_items_leftfilterarrow")?, tiles.find(root, "rm_items_rightfilterarrow")?],
            make: tiles.button(root, "rm_buttonx", Button::X)?,
            exit: tiles.button(root, "rm_buttonb", Button::B)?,
            data: tiles.find(root, "rm_itemdata"),
            icon: tiles.find(root, "rm_itemicon"),
            quantity: Quantity::build(tiles),
            root,
        })
    }

    pub fn draw(&mut self, tiles: &mut Tiles, list: &mut DrawList, colors: &SystemColors, esm: &EsmContents, bench: &Bench) -> Vec<(Rect, usize)> {
        let shelf = bench.shelf.and_then(|i| bench.shelves.get(i));
        tiles.set(self.title, "string", shelf.map_or_else(|| esm.text("sRecipes", "RECETTES"), |(_, name)| name.as_str()));
        tiles.set(self.place, "string", esm.names.get(&bench.place).map_or("", String::as_str));
        for arrow in self.arrows {
            tiles.set(arrow, "visible", bench.shelves.len() > 1);
        }

        let rows: Vec<Row> = bench.rows().map(|e| Row::new(pipboy::shorten(&e.name)).with("_value", "")).collect();
        self.recipes.select(tiles, &rows, bench.selected, bench.hovering);
        let able: Vec<bool> = bench.rows().map(|e| e.times > 0).collect();
        shade(tiles, &self.recipes, &able);

        let entry = bench.entry();
        let recipe = entry.and_then(|e| esm.recipes.get(&e.form));
        let requirement = recipe.and_then(|r| r.skill).filter(|&(_, level)| level > 0);
        let sentence = requirement.map(|(skill, level)| {
            let name = skill_rank(skill).map(|i| &SKILLS[i]).map_or("", |s| esm.actor_value(s.editor_id, s.fallback_name));
            (format!("{name} ({level})"), level_of(&bench.skills, skill) >= level)
        });
        let (text, met) = sentence.unwrap_or_else(|| (esm.text("sNone", "Néant").to_owned(), true));
        tiles.set(self.skill, "string", text);
        tiles.set(self.skill, "alpha", if met { LIT } else { DIM });

        let needs = recipe.map_or(&[][..], |r| &r.needs);
        let held = |item: &u32| bench.bag.get(item).copied().unwrap_or(0);
        let rows: Vec<Row> = needs
            .iter()
            .map(|(item, n)| {
                let name = esm.names.get(item).map_or("", String::as_str);
                Row::new(format!("{} ({}/{n})", pipboy::shorten(name), held(item))).with("_value", "")
            })
            .collect();
        self.needs.fill(tiles, &rows, 0);
        self.needs.dim(tiles);
        shade(tiles, &self.needs, &needs.iter().map(|(item, n)| held(item) >= *n).collect::<Vec<_>>());

        tiles.set(self.make, "target", entry.is_some_and(|e| e.times > 0));
        if let Some(data) = self.data {
            // La fiche est celle de ce que l'on va obtenir.
            let made = recipe.map(|r| pipboy::all_lines(esm, r.yields.iter().copied()));
            pipboy::item_card(tiles, data, esm, made.as_ref().and_then(|lines| lines.first()));
        }
        if let Some(icon) = self.icon {
            pipboy::picture(tiles, icon, esm, recipe.and_then(|r| r.yields.first()).map(|&(item, _)| item));
        }
        let hot = tiles.draw(self.root, list, colors, Placement::default());
        if let (Some(amount), Some(quantity), Some(entry)) = (bench.amount, &self.quantity, entry) {
            return quantity.draw(tiles, list, colors, amount, entry.times);
        }
        let mut hits = super::talk::hot_rows(Some(&self.recipes), &hot);
        let [left, right] = self.arrows;
        for (tile, code) in [(self.make, MAKE), (self.exit, EXIT), (left, BEFORE), (right, AFTER)] {
            hits.extend(hot.iter().filter(|spot| spot.tile == tile).map(|spot| (spot.rect, code)));
        }
        hits
    }
}

const LIT: f32 = 255.0;
/// Ce qui manque se lit encore, comme un bouton éteint du jeu.
const DIM: f32 = 100.0;

fn shade(tiles: &mut Tiles, list: &List, lit: &[bool]) {
    for (&item, &lit) in list.items.iter().zip(lit) {
        if let Some(text) = tiles.find(item, "listitemtext") {
            tiles.set(text, "alpha", if lit { LIT } else { DIM });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Item, ItemKind, recipes::Recipe};

    fn contents() -> EsmContents {
        let mut esm = EsmContents::default();
        for (form, name) in [(1, "Poudre"), (2, "Douille"), (3, "Cartouche"), (4, "Ragoût")] {
            esm.items.insert(form, Item { kind: ItemKind::Misc, value: 1, weight: 1.0 });
            esm.names.insert(form, name.into());
        }
        for (form, name) in [(50, "Établi"), (60, "Mun."), (61, "Aide")] {
            esm.names.insert(form, name.into());
        }
        let recipe = |name: &str, skill, shelf, needs: &[(u32, i32)], yields: &[(u32, i32)]| Recipe {
            name: name.into(), skill, place: 50, shelf, needs: needs.to_vec(), yields: yields.to_vec(), ..Default::default()
        };
        esm.recipes.insert(100, recipe("Cartouche", Some((39, 25)), 60, &[(1, 2), (2, 1)], &[(3, 1)]));
        esm.recipes.insert(101, recipe("Aliment", None, 61, &[(1, 1)], &[(4, 1)]));
        esm
    }

    #[test]
    fn a_recipe_needs_its_skill_and_every_ingredient() {
        let esm = contents();
        let mut bench = Bench::new(&esm, 50, &[100, 101]);
        let mut skills = [20; 13];
        let bag = BTreeMap::from([(1, 5), (2, 9)]);
        bench.refresh(&esm, bag.clone(), skills);
        assert_eq!(bench.rows().map(|e| (e.form, e.times)).collect::<Vec<_>>(), [(101, 5), (100, 0)], "rangées par nom");
        bench.step(1);
        assert_eq!(bench.confirm(), Wish::Refused);
        skills[7] = 25;
        bench.refresh(&esm, bag.clone(), skills);
        assert_eq!(bench.confirm(), Wish::Make { recipe: 100, times: 1 }, "la poudre ne suffit qu'à deux");
    }

    #[test]
    fn plenty_asks_how_many_and_the_shelves_go_round() {
        let esm = contents();
        let mut bench = Bench::new(&esm, 50, &[100, 101]);
        bench.refresh(&esm, BTreeMap::from([(1, 30)]), [50; 13]);
        assert_eq!(bench.confirm(), Wish::Nothing);
        bench.step(-1);
        bench.turn(1);
        assert_eq!(bench.confirm(), Wish::Make { recipe: 101, times: 12 });
        bench.turn(1);
        assert_eq!(bench.rows().map(|e| e.form).collect::<Vec<_>>(), [101], "Aide, puis Mun.");
        bench.turn(1);
        assert_eq!(bench.rows().map(|e| e.form).collect::<Vec<_>>(), [100]);
        bench.turn(1);
        assert_eq!(bench.rows().count(), 2);
        assert_eq!(bench.back(), Wish::Close);
    }

    #[test]
    #[ignore]
    fn the_games_screen_shows_recipes_and_ingredients() {
        use crate::{game::tile::Library, vfs::VirtualFileSystem};
        let vfs = std::sync::Arc::new(VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap());
        let settings = crate::render::world::game_settings(&vfs);
        let esm = contents();
        let mut tiles = Tiles::new(Library::load(vfs, &settings, esm.texts.clone()));
        let mut panel = Panel::build(&mut tiles).unwrap();
        let mut bench = Bench::new(&esm, 50, &[100, 101]);
        bench.refresh(&esm, BTreeMap::from([(1, 5)]), [50; 13]);
        let mut list = DrawList::default();
        let mut codes = |bench: &Bench| {
            list.clear();
            let hits = panel.draw(&mut tiles, &mut list, &Default::default(), &esm, bench);
            hits.into_iter().map(|(_, code)| code).collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(codes(&bench), [0, 1, MAKE, EXIT, BEFORE, AFTER].into());
        bench.step(1);
        assert_eq!(codes(&bench), [0, 1, EXIT, BEFORE, AFTER].into(), "sans douille, rien à accepter");
        let shown = tiles.find(panel.needs.items[1], "listitemtext").unwrap();
        assert_eq!(tiles.get(shown, "string").text(), "Douille (0/1)");
    }
}
