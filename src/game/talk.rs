//! Les écrans de la parole, ceux du jeu : le menu de dialogue (`menus\dialog\dialog_menu.xml`) et
//! la boîte de message (`menus\message_menu.xml`).
//!
//! Comme pour le HUD, le fichier fait tout le dessin et attend du code quelques traits : pour le
//! dialogue, `_DialogVisible` et `_ShowingText` sur le menu, le nom du locuteur dans
//! `DM_SpeakerNameLabel`, sa phrase dans `DM_SpeakerText`, et une ligne du gabarit
//! `DM_TopicTemplate` par sujet dans `DM_TopicList`. Le fond noir, les crochets et la place de
//! chaque élément sont des formules du fichier, qui suivent ces deux traits — le menu passe ainsi
//! de la phrase à la liste des sujets sans que le code ne déplace rien.

use super::pipboy::{List, Row};
use super::tile::draw::HotSpot;
use super::tile::{TileId, Tiles};
use crate::render::ui::Rect;

/// Ce que le menu de dialogue montre.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DialogView {
    pub name: String,
    /// La phrase dite, ou rien quand c'est au joueur de choisir.
    pub text: Option<String>,
    pub choices: Vec<String>,
    pub selected: usize,
}

/// Ce que la boîte de message montre.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageView {
    pub title: String,
    pub text: String,
    pub buttons: Vec<String>,
    pub selected: usize,
}

/// Le nombre de sujets visibles avant que la liste ne défile.
const TOPICS_SHOWN: usize = 5;
/// `_MinListHeight` de `dialog_menu.xml`.
const MIN_LIST_HEIGHT: f32 = 110.0;

pub struct DialogScreen {
    pub root: TileId,
    name: Option<TileId>,
    text: Option<TileId>,
    topics: Option<List>,
}

impl DialogScreen {
    pub fn build(tiles: &mut Tiles) -> Option<DialogScreen> {
        let root = tiles.load_menu("dialog_menu.xml")?;
        let topics = tiles.find(root, "DM_TopicList").map(|list| List::new(tiles, list, "DM_TopicTemplate"));
        Some(DialogScreen {
            root,
            name: tiles.find(root, "DM_SpeakerNameLabel"),
            text: tiles.find(root, "DM_SpeakerText"),
            topics,
        })
    }

    pub fn update(&mut self, tiles: &mut Tiles, view: &DialogView) {
        tiles.set(self.root, "visible", true);
        tiles.set(self.root, "_DialogVisible", true);
        tiles.set(self.root, "_ShowingText", view.text.is_some());
        if let Some(name) = self.name {
            tiles.set(name, "string", view.name.as_str());
        }
        if let Some(text) = self.text {
            tiles.set(text, "string", view.text.clone().unwrap_or_default());
        }
        if let Some(list) = self.topics.as_mut() {
            // Chaque ligne porte son opacité (`_line_alpha`), que le gabarit laisse vide : le jeu
            // y grise les sujets déjà épuisés. Sans elle, le texte est transparent.
            let rows: Vec<Row> = match view.text {
                Some(_) => Vec::new(),
                None => view.choices.iter().map(|c| Row::new(c).with("_line_alpha", 255.0)).collect(),
            };
            list.fill(tiles, &rows, view.selected);
            // La hauteur de la liste est le plus grand de `_MinListHeight` et de ce que le code
            // y met : celle des lignes, jusqu'à cinq, au-delà desquelles elle défile.
            let heights: Vec<f32> = list.items.iter().map(|&item| tiles.num(item, "height")).collect();
            let shown: f32 = heights.iter().take(TOPICS_SHOWN).sum();
            tiles.set(self.root, "_MinListHeight", shown.max(MIN_LIST_HEIGHT));
            list.fill(tiles, &rows, view.selected);
        }
    }

    /// Les zones cliquables de chaque sujet, dans l'ordre de la liste.
    pub fn hot(&self, hot: &[HotSpot]) -> Vec<(Rect, usize)> {
        hot_rows(self.topics.as_ref(), hot)
    }
}

pub struct MessageScreen {
    pub root: TileId,
    title: Option<TileId>,
    text: Option<TileId>,
    buttons: Option<List>,
}

impl MessageScreen {
    pub fn build(tiles: &mut Tiles) -> Option<MessageScreen> {
        let root = tiles.load_menu("message_menu.xml")?;
        let buttons = tiles.find(root, "MM_ButtonList").map(|list| List::new(tiles, list, "MM_ButtonTemplate"));
        Some(MessageScreen {
            root,
            title: tiles.find(root, "MM_Title"),
            text: tiles.find(root, "MM_MessageText"),
            buttons,
        })
    }

    pub fn update(&mut self, tiles: &mut Tiles, view: &MessageView) {
        tiles.set(self.root, "visible", true);
        if let Some(title) = self.title {
            tiles.set(title, "string", view.title.as_str());
        }
        if let Some(text) = self.text {
            tiles.set(text, "string", view.text.as_str());
        }
        if let Some(list) = self.buttons.as_mut() {
            let rows: Vec<Row> = view.buttons.iter().map(Row::new).collect();
            list.fill(tiles, &rows, view.selected);
        }
    }

    pub fn hot(&self, hot: &[HotSpot]) -> Vec<(Rect, usize)> {
        hot_rows(self.buttons.as_ref(), hot)
    }
}

/// La saisie du nom (`menus\dialog\texteditmenu.xml`), ouverte par `GetPlayerName`.
pub struct NameScreen {
    pub root: TileId,
    text: Option<TileId>,
}

impl NameScreen {
    pub fn build(tiles: &mut Tiles) -> Option<NameScreen> {
        let root = tiles.load_menu("texteditmenu.xml")?;
        Some(NameScreen { root, text: tiles.find(root, "textedit_text") })
    }

    pub fn update(&mut self, tiles: &mut Tiles, name: &str) {
        tiles.set(self.root, "visible", true);
        if let Some(text) = self.text {
            // Le curseur du jeu est un trait bas qui suit le texte.
            tiles.set(text, "string", format!("{name}_"));
        }
    }
}

fn hot_rows(list: Option<&List>, hot: &[HotSpot]) -> Vec<(Rect, usize)> {
    let Some(list) = list else { return Vec::new() };
    hot.iter()
        .filter_map(|spot| Some((spot.rect, list.items.iter().position(|&item| item == spot.tile)?)))
        .collect()
}
