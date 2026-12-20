//! Les écrans de la création du personnage qui passent par `menus\chargen\char_gen_menu.xml` :
//! pour l'instant, les compétences marquées.
//!
//! Le fichier est le `CharGenMenu` hérité de Fallout 3, un même écran pour les attributs, les
//! compétences et les traits : une liste à gauche (`CGM_ItemList`), l'icône et la description de
//! la ligne choisie à droite, un compteur, et deux boutons, « Rétablir » et « OK ». Il dessine
//! tout et attend du code le titre (`CGM_Headline_Title`), les lignes — gabarit
//! `CGM_SelectItemTemplate`, dont le carré `CGM_Template_ItemMarker` suit le trait `_selected` —,
//! et deux traits sur le menu : `_CurrPoints` et `_MaxPoints`. Le bouton « OK » ne s'allume que
//! quand ils sont égaux : c'est le fichier, et non le code, qui interdit de valider à deux
//! compétences.
//!
//! Les textes viennent du plugin : le titre de `sSkillsTitle`, le compteur de `sSkillsCount`.
//! La version française de `FalloutNV.esm` a recopié dans `sSkillsTitle` le texte de
//! `sTraitsTitle` (« TRAITS OPTIONNELS : %d/%d sélectionné(s) ») ; c'est ce que le jeu français
//! affiche, et ce que ce moteur affiche donc aussi.

use super::pipboy::{List, Row};
use super::tile::draw::HotSpot;
use super::tile::{TileId, Tiles};
use crate::render::ui::Rect;

/// Numéro de zone cliquable du bouton « Rétablir », après ceux des lignes.
pub const RESET: usize = 1_000;
/// Numéro de zone cliquable du bouton « OK ».
pub const DONE: usize = 1_001;

/// Ce que l'écran des compétences marquées montre.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagView {
    pub title: String,
    /// Chaque compétence : son nom, sa valeur avec le bonus si elle est marquée, et si elle
    /// l'est.
    pub rows: Vec<(String, u8, bool)>,
    pub cursor: usize,
    pub icon: String,
    pub description: String,
    pub counter: String,
    pub chosen: usize,
    pub max: usize,
}

pub struct TagSkillsScreen {
    pub root: TileId,
    title: Option<TileId>,
    list: Option<List>,
    icon: Option<TileId>,
    text: Option<TileId>,
    counter: Option<TileId>,
    reset: Option<TileId>,
    done: Option<TileId>,
}

impl TagSkillsScreen {
    pub fn build(tiles: &mut Tiles) -> Option<TagSkillsScreen> {
        let root = tiles.load_menu("char_gen_menu.xml")?;
        let list = tiles.find(root, "CGM_ItemList").map(|list| List::new(tiles, list, "CGM_SelectItemTemplate"));
        Some(TagSkillsScreen {
            root,
            title: tiles.find(root, "CGM_Headline_Title"),
            list,
            icon: tiles.find(root, "CGM_SelectionIcon"),
            text: tiles.find(root, "CGM_SelectionText"),
            counter: tiles.find(root, "CGM_PointCounter"),
            reset: tiles.find(root, "CGM_ResetButton"),
            done: tiles.find(root, "CGM_DoneButton"),
        })
    }

    pub fn update(&mut self, tiles: &mut Tiles, view: &TagView) {
        tiles.set(self.root, "visible", true);
        tiles.set(self.root, "_CurrPoints", view.chosen as f32);
        tiles.set(self.root, "_MaxPoints", view.max as f32);
        if let Some(title) = self.title {
            tiles.set(title, "string", view.title.as_str());
        }
        if let Some(list) = self.list.as_mut() {
            // Comme les sujets du dialogue, chaque ligne porte son opacité, que le gabarit
            // laisse vide.
            let rows: Vec<Row> = view
                .rows
                .iter()
                .map(|(name, value, selected)| {
                    Row::new(name.as_str())
                        .with("_ValueString", value.to_string())
                        .with("_selected", *selected)
                        .with("_line_alpha", 255.0)
                })
                .collect();
            list.fill(tiles, &rows, view.cursor);
        }
        if let Some(icon) = self.icon {
            tiles.set(icon, "filename", view.icon.as_str());
            tiles.set(icon, "visible", !view.icon.is_empty());
        }
        if let Some(text) = self.text {
            tiles.set(text, "string", view.description.as_str());
        }
        if let Some(counter) = self.counter {
            tiles.set(counter, "string", view.counter.as_str());
        }
    }

    /// Les zones cliquables : chaque ligne par son rang, puis [`RESET`] et [`DONE`].
    pub fn hot(&self, hot: &[HotSpot]) -> Vec<(Rect, usize)> {
        let mut out = Vec::new();
        for spot in hot {
            if let Some(row) = self.list.as_ref().and_then(|l| l.items.iter().position(|&item| item == spot.tile)) {
                out.push((spot.rect, row));
            } else if Some(spot.tile) == self.reset {
                out.push((spot.rect, RESET));
            } else if Some(spot.tile) == self.done {
                out.push((spot.rect, DONE));
            }
        }
        out
    }
}

/// Remplace dans l'ordre les `%d` d'un texte du plugin par des nombres, comme le `printf` du
/// moteur d'origine.
pub fn printf(text: &str, numbers: &[usize]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut numbers = numbers.iter();
    let mut rest = text;
    while let Some(at) = rest.find("%d") {
        out.push_str(&rest[..at]);
        match numbers.next() {
            Some(n) => out.push_str(&n.to_string()),
            None => out.push_str("%d"),
        }
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    out
}

/// Ce que le joueur a choisi jusqu'ici.
#[derive(Debug, Clone, PartialEq)]
pub struct TagChoice {
    /// Les compétences marquées, par rang dans `SKILLS`.
    pub chosen: Vec<usize>,
    /// Ce que le test de Doc proposait, rendu par « Rétablir ».
    pub suggested: Vec<usize>,
    pub cursor: usize,
    /// Ouvert par une quête, qui attend la fermeture pour reprendre.
    pub quest: bool,
}

/// Le nombre de compétences à marquer.
pub const TAGS: usize = 3;

impl TagChoice {
    pub fn new(suggested: Vec<usize>, quest: bool) -> Self {
        Self { cursor: suggested.first().copied().unwrap_or(0), chosen: suggested.clone(), suggested, quest }
    }

    /// Marque ou démarque une compétence. Rend `false` si le geste est refusé : une quatrième.
    pub fn toggle(&mut self, skill: usize) -> bool {
        match self.chosen.iter().position(|&s| s == skill) {
            Some(at) => {
                self.chosen.remove(at);
                true
            }
            None if self.chosen.len() < TAGS => {
                self.chosen.push(skill);
                true
            }
            None => false,
        }
    }

    pub fn reset(&mut self) {
        self.chosen = self.suggested.clone();
    }

    pub fn complete(&self) -> bool {
        self.chosen.len() == TAGS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printf_fills_numbers_in_order() {
        assert_eq!(printf("TRAITS OPTIONNELS :  %d/%d sélectionné(s)", &[2, 3]), "TRAITS OPTIONNELS :  2/3 sélectionné(s)");
        assert_eq!(printf("Spécialiser %d compétence", &[1]), "Spécialiser 1 compétence");
        assert_eq!(printf("%d et %d", &[4]), "4 et %d");
    }

    #[test]
    fn three_tags_at_most_and_reset_restores_the_test() {
        let mut choice = TagChoice::new(vec![9, 5, 1], true);
        assert!(choice.complete());
        assert!(!choice.toggle(3), "une quatrième compétence est refusée");
        assert!(choice.toggle(5));
        assert!(!choice.complete());
        assert!(choice.toggle(3));
        assert_eq!(choice.chosen, vec![9, 1, 3]);
        choice.reset();
        assert_eq!(choice.chosen, vec![9, 5, 1]);
    }
}
