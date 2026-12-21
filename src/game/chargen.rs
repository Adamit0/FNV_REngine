//! Les écrans de choix de la création du personnage : les compétences marquées et les traits.
//!
//! Deux fichiers du jeu, une même forme. Les compétences passent par
//! `menus\chargen\char_gen_menu.xml`, le `CharGenMenu` hérité de Fallout 3 ; les traits par
//! `menus\trait_menu.xml`, le `TraitMenu`. Chacun dessine tout : une liste à gauche, dont le
//! gabarit coche la ligne par le trait `_selected`, l'icône et la description de la ligne choisie
//! à droite, un compteur, et deux boutons, « Rétablir » et « OK ». Le code fournit le titre, les
//! lignes, l'icône, le texte, le compteur, et deux traits sur le menu : `_CurrPoints` et
//! `_MaxPoints`. Dans `char_gen_menu.xml`, le bouton « OK » ne s'allume que quand ils sont
//! égaux : c'est le fichier, et non le code, qui interdit de valider à deux compétences. Le
//! `TraitMenu`, lui, laisse toujours sortir — les traits sont facultatifs.
//!
//! Les deux fichiers ne donnent pas les mêmes noms à leurs tuiles ; [`Layout`] les range.
//!
//! Les textes viennent du plugin. Pour les compétences, le titre est `sSkillsTitle` et le
//! compteur `sSkillsCount` ; la version française de `FalloutNV.esm` a recopié dans
//! `sSkillsTitle` le texte de `sTraitsTitle` (« TRAITS OPTIONNELS : %d/%d sélectionné(s) »),
//! c'est ce que le jeu français affiche, et ce que ce moteur affiche donc aussi. Pour les traits,
//! `sTraitMenuTitleText` (« CHOISIR JUSQU'À %d TRAIT(S) ») et `sTraitMenuCounter`
//! (« %d TRAITS RESTANTS »), chacun avec sa variante au singulier.

use super::pipboy::{List, Row};
use super::tile::draw::HotSpot;
use super::tile::{TileId, Tiles};
use crate::render::ui::Rect;

/// Numéro de zone cliquable du bouton « Rétablir », après ceux des lignes.
pub const RESET: usize = 1_000;
/// Numéro de zone cliquable du bouton « OK ».
pub const DONE: usize = 1_001;

/// Le nombre de compétences à marquer.
pub const TAGS: usize = 3;
/// Le nombre maximal de traits. Il n'est pas dans le plugin : le jeu l'écrit dans son titre,
/// « CHOISIR JUSQU'À 2 TRAIT(S) ».
pub const TRAITS: usize = 2;

/// Lequel des deux écrans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Chooser {
    TagSkills,
    Traits,
}

impl Chooser {
    /// Combien choisir.
    pub fn max(self) -> usize {
        match self {
            Chooser::TagSkills => TAGS,
            Chooser::Traits => TRAITS,
        }
    }

    /// Faut-il en choisir exactement [`Chooser::max`] pour valider ?
    pub fn exact(self) -> bool {
        self == Chooser::TagSkills
    }
}

/// Ce qu'un écran de choix montre.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChoiceView {
    pub title: String,
    /// Chaque ligne : son libellé, sa valeur s'il en a une, et si elle est cochée.
    pub rows: Vec<(String, Option<u8>, bool)>,
    pub cursor: usize,
    pub icon: String,
    pub description: String,
    pub counter: String,
    pub chosen: usize,
    pub max: usize,
}

/// Les noms des tuiles d'un fichier.
struct Layout {
    file: &'static str,
    title: &'static str,
    list: &'static str,
    template: &'static str,
    icon: &'static str,
    text: &'static str,
    counter: &'static str,
    reset: &'static str,
    done: &'static str,
}

const TAG_SKILLS: Layout = Layout {
    file: "char_gen_menu.xml",
    title: "CGM_Headline_Title",
    list: "CGM_ItemList",
    template: "CGM_SelectItemTemplate",
    icon: "CGM_SelectionIcon",
    text: "CGM_SelectionText",
    counter: "CGM_PointCounter",
    reset: "CGM_ResetButton",
    done: "CGM_DoneButton",
};

const TRAIT_MENU: Layout = Layout {
    file: "trait_menu.xml",
    title: "LUM_Headline_Title",
    list: "LUM_PerkList",
    template: "LUM_PerkTemplate",
    icon: "LUM_SelectionIcon",
    text: "TM_DescriptionText",
    counter: "LUM_PointCounter",
    reset: "LUM_ResetButton",
    done: "LUM_ContinueButton",
};

/// Un écran de choix chargé.
pub struct ChoiceScreen {
    pub root: TileId,
    title: Option<TileId>,
    list: Option<List>,
    icon: Option<TileId>,
    text: Option<TileId>,
    counter: Option<TileId>,
    reset: Option<TileId>,
    done: Option<TileId>,
}

impl ChoiceScreen {
    pub fn build(tiles: &mut Tiles, chooser: Chooser) -> Option<ChoiceScreen> {
        let layout = match chooser {
            Chooser::TagSkills => &TAG_SKILLS,
            Chooser::Traits => &TRAIT_MENU,
        };
        let root = tiles.load_menu(layout.file)?;
        let list = tiles.find(root, layout.list).map(|list| List::new(tiles, list, layout.template));
        Some(ChoiceScreen {
            root,
            title: tiles.find(root, layout.title),
            list,
            icon: tiles.find(root, layout.icon),
            text: tiles.find(root, layout.text),
            counter: tiles.find(root, layout.counter),
            reset: tiles.find(root, layout.reset),
            done: tiles.find(root, layout.done),
        })
    }

    pub fn update(&mut self, tiles: &mut Tiles, view: &ChoiceView) {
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
                .map(|(label, value, selected)| {
                    let row = Row::new(label.as_str()).with("_selected", *selected).with("_line_alpha", 255.0);
                    match value {
                        Some(value) => row.with("_ValueString", value.to_string()),
                        None => row,
                    }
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

/// Ce que le joueur a choisi jusqu'ici sur l'un des deux écrans.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub chooser: Chooser,
    /// Ce qu'on peut choisir, dans l'ordre de la liste : des rangs dans `SKILLS` pour les
    /// compétences, des FormID de `PERK` pour les traits.
    pub options: Vec<u32>,
    pub chosen: Vec<u32>,
    /// Ce que « Rétablir » rend : les suggestions du test de Doc pour les compétences, aucun
    /// trait pour les traits.
    pub suggested: Vec<u32>,
    /// Rang de la ligne choisie dans `options`.
    pub cursor: usize,
    /// Ouvert par une quête, qui attend la fermeture pour reprendre.
    pub quest: bool,
}

impl Choice {
    pub fn new(chooser: Chooser, options: Vec<u32>, chosen: Vec<u32>, suggested: Vec<u32>, quest: bool) -> Self {
        let cursor = chosen.first().and_then(|c| options.iter().position(|o| o == c)).unwrap_or(0);
        Self { chooser, options, chosen, suggested, cursor, quest }
    }

    /// Coche ou décoche une ligne. Rend `false` si le geste est refusé : une de trop.
    pub fn toggle(&mut self, row: usize) -> bool {
        let Some(&option) = self.options.get(row) else { return false };
        self.cursor = row;
        match self.chosen.iter().position(|&c| c == option) {
            Some(at) => {
                self.chosen.remove(at);
                true
            }
            None if self.chosen.len() < self.chooser.max() => {
                self.chosen.push(option);
                true
            }
            None => false,
        }
    }

    pub fn reset(&mut self) {
        self.chosen = self.suggested.clone();
    }

    /// Le joueur peut valider.
    pub fn complete(&self) -> bool {
        !self.chooser.exact() || self.chosen.len() == self.chooser.max()
    }

    pub fn move_cursor(&mut self, delta: i32) {
        let count = self.options.len().max(1) as i32;
        self.cursor = (self.cursor as i32 + delta).rem_euclid(count) as usize;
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
    fn three_tags_exactly_and_reset_restores_the_test() {
        let options: Vec<u32> = (0..13).collect();
        let mut choice = Choice::new(Chooser::TagSkills, options, vec![9, 5, 1], vec![9, 5, 1], true);
        assert_eq!(choice.cursor, 9, "le curseur part de la première suggestion");
        assert!(choice.complete());
        assert!(!choice.toggle(3), "une quatrième compétence est refusée");
        assert!(choice.toggle(5));
        assert!(!choice.complete(), "il en faut exactement trois");
        assert!(choice.toggle(3));
        assert_eq!(choice.chosen, vec![9, 1, 3]);
        choice.reset();
        assert_eq!(choice.chosen, vec![9, 5, 1]);
    }

    #[test]
    fn traits_are_optional_and_capped_at_two() {
        let mut choice = Choice::new(Chooser::Traits, vec![0x10, 0x20, 0x30], Vec::new(), Vec::new(), true);
        assert!(choice.complete(), "aucun trait, c'est permis");
        assert!(choice.toggle(0) && choice.toggle(2));
        assert!(!choice.toggle(1), "pas de troisième trait");
        assert_eq!(choice.chosen, vec![0x10, 0x30]);
        assert_eq!(choice.cursor, 1, "le curseur suit la ligne touchée, même refusée");
        choice.cursor = 0;
        choice.move_cursor(-1);
        assert_eq!(choice.cursor, 2, "la liste boucle par le haut");
        choice.move_cursor(2);
        assert_eq!(choice.cursor, 1);
        choice.reset();
        assert!(choice.chosen.is_empty());
    }
}
