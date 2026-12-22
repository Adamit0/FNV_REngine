//! La montée de niveau : `menus\levelup_menu.xml`, le `LevelUpMenu` du jeu.
//!
//! Le fichier dessine deux pages. La première liste les treize compétences, chacune entre deux
//! flèches ; la seconde les aptitudes, avec un carré devant celle qu'on choisit. À droite, le Vault Boy
//! et le texte de la ligne, puis le compteur ; trois boutons au-dessus : « Rétablir », « Continuer » (ou
//! « OK » sur la dernière page) et « Retour ». Le fichier tient lui-même deux règles : « Continuer » ne
//! s'allume que quand `_CurrPoints` égale `_MaxPoints`, et une flèche ne se montre que si elle sert.
//!
//! Le même écran sert aux points qu'une aptitude donne ensuite : le S.P.E.C.I.A.L. d'« Entraînement
//! intensif » et la compétence de « Marquer ! ». Le jeu ouvre pour eux un écran de la création du
//! personnage ; ici ce sont les deux pages de celui-ci.

use super::pipboy::{List, Row};
use super::tile::draw::HotSpot;
use super::tile::{TileId, Tiles};
use crate::render::ui::Rect;

/// Numéros des zones cliquables, après ceux des lignes. Les flèches portent en plus le rang de leur
/// ligne.
pub const RESET: usize = 1_000;
pub const CONTINUE: usize = 1_001;
pub const BACK: usize = 1_002;
pub const LESS: usize = 2_000;
pub const MORE: usize = 3_000;

/// Une aptitude tous les deux niveaux. Le plugin ne donne pas ce pas : il est dans l'exécutable.
pub const PERK_EVERY: u32 = 2;

/// Ce que l'écran sert à placer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Un niveau : les points de compétence, puis une aptitude s'il y a lieu.
    Level,
    /// Des points de S.P.E.C.I.A.L.
    Special,
    /// Une compétence à marquer.
    Tag,
}

/// Une ligne à flèches.
#[derive(Debug, Clone, PartialEq)]
pub struct Gauge {
    /// La valeur acquise.
    pub base: u8,
    /// Ce que les effets passagers y ajoutent en ce moment.
    pub extra: i32,
    pub added: u8,
}

/// Une ligne à cocher : une aptitude, ou une compétence à marquer.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub id: u32,
    /// Les conditions sont remplies ; sinon la ligne se lit, grisée, mais ne se coche pas.
    pub open: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LevelUp {
    pub kind: Kind,
    /// Le niveau atteint.
    pub level: u32,
    pub points: u32,
    pub gauges: Vec<Gauge>,
    /// La plus haute valeur d'une ligne : 100 pour une compétence, 10 pour le S.P.E.C.I.A.L.
    pub cap: u8,
    pub picks: Vec<Pick>,
    pub picked: Option<u32>,
    /// 0 pour les flèches, 1 pour les cases.
    pub page: usize,
    pub cursor: [usize; 2],
}

/// Ce qu'un geste a produit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Refused,
    Changed,
    /// La page suivante ou la précédente vient de s'ouvrir.
    Turned,
    /// Tout est placé, le joueur a validé.
    Done,
}

impl LevelUp {
    pub fn new(kind: Kind, level: u32, points: u32, gauges: Vec<Gauge>, cap: u8, picks: Vec<Pick>) -> Self {
        // Au plus haut partout, il reste des points sans place : ils sont perdus, pas exigés.
        let room: u32 = gauges.iter().map(|g| u32::from(cap.saturating_sub(g.base))).sum();
        let page = usize::from(gauges.is_empty());
        Self { kind, level, points: points.min(room), gauges, cap, picks, picked: None, page, cursor: [0; 2] }
    }

    pub fn last_page(&self) -> usize {
        usize::from(!self.picks.is_empty())
    }

    pub fn added(&self) -> u32 {
        self.gauges.iter().map(|g| u32::from(g.added)).sum()
    }

    /// Placés et à placer, sur la page ouverte. Sans aucune aptitude permise, la page n'exige rien.
    pub fn progress(&self) -> (u32, u32) {
        match self.page {
            0 => (self.added(), self.points),
            _ => (u32::from(self.picked.is_some()), u32::from(self.picks.iter().any(|p| p.open))),
        }
    }

    fn rows(&self) -> usize {
        if self.page == 0 { self.gauges.len() } else { self.picks.len() }
    }

    pub fn row(&self) -> usize {
        self.cursor[self.page]
    }

    pub fn hover(&mut self, row: usize) {
        if row < self.rows() {
            self.cursor[self.page] = row;
        }
    }

    pub fn move_cursor(&mut self, by: i32) {
        let count = self.rows().max(1) as i32;
        self.cursor[self.page] = (self.row() as i32 + by).rem_euclid(count) as usize;
    }

    /// Ajoute ou retire des points à la ligne choisie, autant que possible.
    pub fn adjust(&mut self, by: i32) -> Step {
        let left = (self.points - self.added()) as i32;
        let (page, cap) = (self.page, i32::from(self.cap));
        let Some(gauge) = self.gauges.get_mut(self.cursor[0]).filter(|_| page == 0) else { return Step::Refused };
        let room = cap - i32::from(gauge.base) - i32::from(gauge.added);
        let by = by.clamp(-i32::from(gauge.added), left.min(room).max(0));
        gauge.added = (i32::from(gauge.added) + by) as u8;
        if by == 0 { Step::Refused } else { Step::Changed }
    }

    /// Un geste : une ligne, une flèche ou un bouton.
    pub fn press(&mut self, what: usize) -> Step {
        match what {
            RESET if self.page == 0 => self.gauges.iter_mut().for_each(|g| g.added = 0),
            RESET => self.picked = None,
            CONTINUE => {
                let (placed, wanted) = self.progress();
                if placed != wanted {
                    return Step::Refused;
                }
                if self.page < self.last_page() {
                    self.page = 1;
                    return Step::Turned;
                }
                return Step::Done;
            }
            BACK if self.page == 1 && !self.gauges.is_empty() => {
                self.page = 0;
                return Step::Turned;
            }
            BACK => return Step::Refused,
            _ if what >= MORE => {
                self.hover(what - MORE);
                return self.adjust(1);
            }
            _ if what >= LESS => {
                self.hover(what - LESS);
                return self.adjust(-1);
            }
            row => {
                self.hover(row);
                if self.page == 0 {
                    return Step::Refused;
                }
                let Some(pick) = self.picks.get(row).filter(|p| p.open) else { return Step::Refused };
                self.picked = if self.picked == Some(pick.id) { None } else { Some(pick.id) };
            }
        }
        Step::Changed
    }
}

/// Une ligne telle qu'elle s'affiche.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LineView {
    pub label: String,
    /// La valeur acquise, ce que les effets y ajoutent, et les points placés.
    pub gauge: Option<(f32, f32, f32)>,
    pub selected: bool,
    pub dimmed: bool,
}

/// Ce que l'écran montre.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LevelView {
    pub title: String,
    pub page: usize,
    pub last_page: usize,
    /// Le retour a où aller.
    pub back: bool,
    pub rows: Vec<LineView>,
    pub cap: f32,
    pub cursor: usize,
    pub icon: String,
    pub description: String,
    pub counter: String,
    pub placed: u32,
    pub wanted: u32,
}

/// Le menu chargé.
pub struct LevelScreen {
    root: TileId,
    title: Option<TileId>,
    lists: [Option<List>; 2],
    icon: Option<TileId>,
    text: Option<TileId>,
    counter: Option<TileId>,
    reset: Option<TileId>,
    next: Option<TileId>,
    back: Option<TileId>,
    page: usize,
}

impl LevelScreen {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let root = tiles.load_menu("levelup_menu.xml")?;
        let list = |name: &str, template| tiles.find(root, name).map(|list| List::new(tiles, list, template));
        let lists = [list("LUM_SkillList", "LUM_SkillTemplate"), list("LUM_PerkList", "LUM_PerkTemplate")];
        Some(Self {
            root,
            title: tiles.find(root, "LUM_Headline_Title"),
            lists,
            icon: tiles.find(root, "LUM_SelectionIcon"),
            text: tiles.find(root, "LUM_SelectionText"),
            counter: tiles.find(root, "LUM_PointCounter"),
            reset: tiles.find(root, "LUM_ResetButton"),
            next: tiles.find(root, "LUM_ContinueButton"),
            back: tiles.find(root, "LUM_BackButton"),
            page: 0,
        })
    }

    pub fn root(&self) -> TileId {
        self.root
    }

    pub fn update(&mut self, tiles: &mut Tiles, view: &LevelView) {
        self.page = view.page;
        tiles.set(self.root, "visible", true);
        tiles.set(self.root, "_CurrentPage", view.page as f32);
        tiles.set(self.root, "_EndPage", view.last_page as f32);
        tiles.set(self.root, "_CurrPoints", view.placed as f32);
        tiles.set(self.root, "_MaxPoints", view.wanted as f32);
        for (tile, text) in [(self.title, &view.title), (self.text, &view.description), (self.counter, &view.counter)] {
            if let Some(tile) = tile {
                tiles.set(tile, "string", text.as_str());
            }
        }
        if let Some(icon) = self.icon {
            tiles.set(icon, "filename", view.icon.as_str());
            tiles.set(icon, "visible", !view.icon.is_empty());
        }
        if let Some(back) = self.back {
            tiles.set(back, "visible", view.back);
        }
        if let Some(list) = self.lists.get_mut(view.page).and_then(Option::as_mut) {
            let rows: Vec<Row> = view
                .rows
                .iter()
                .map(|line| {
                    let row = Row::new(line.label.as_str()).with("_line_alpha", 255.0).with("_selected", line.selected);
                    match line.gauge {
                        Some((base, extra, added)) => row
                            .with("_MaxValue", view.cap)
                            .with("_BaseValue", base)
                            .with("_ExtraValue", extra)
                            .with("_AddedValue", added)
                            .with("_DisplayString", format!("{}", (base + extra + added).clamp(0.0, view.cap))),
                        None => row.with("_TextAlpha", if line.dimmed { 100.0 } else { 255.0 }),
                    }
                })
                .collect();
            list.fill(tiles, &rows, view.cursor);
        }
    }

    /// Les zones cliquables. Une flèche est posée sur sa ligne : elle passe devant, pour que le clic
    /// qui touche les deux soit pour elle.
    pub fn hot(&self, tiles: &Tiles, hot: &[HotSpot]) -> Vec<(Rect, usize)> {
        let items = self.lists[self.page.min(1)].as_ref().map_or(&[][..], |l| &l.items[..]);
        let arrows: Vec<(Option<TileId>, Option<TileId>)> = items
            .iter()
            .map(|&item| (tiles.find(item, "LUM_Template_LeftArrow"), tiles.find(item, "LUM_Template_RightArrow")))
            .collect();
        let buttons = [(self.reset, RESET), (self.next, CONTINUE), (self.back, BACK)];
        let mut out: Vec<(Rect, usize)> = hot
            .iter()
            .filter_map(|spot| {
                let tile = Some(spot.tile);
                let what = items
                    .iter()
                    .position(|&item| item == spot.tile)
                    .or_else(|| arrows.iter().position(|a| a.0 == tile).map(|row| LESS + row))
                    .or_else(|| arrows.iter().position(|a| a.1 == tile).map(|row| MORE + row))
                    .or_else(|| buttons.iter().find(|b| b.0 == tile).map(|b| b.1))?;
                Some((spot.rect, what))
            })
            .collect();
        out.sort_by_key(|&(_, what)| what < LESS);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gauges(values: &[u8]) -> Vec<Gauge> {
        values.iter().map(|&base| Gauge { base, extra: 0, added: 0 }).collect()
    }

    #[test]
    fn every_point_must_be_placed_before_the_perks() {
        let picks = vec![Pick { id: 7, open: false }, Pick { id: 8, open: true }];
        let mut menu = LevelUp::new(Kind::Level, 2, 12, gauges(&[95, 20]), 100, picks);
        assert_eq!(menu.press(CONTINUE), Step::Refused);
        assert_eq!(menu.adjust(12), Step::Changed);
        assert_eq!(menu.gauges[0].added, 5, "une compétence s'arrête à cent");
        assert_eq!(menu.press(MORE + 1), Step::Changed);
        assert_eq!(menu.adjust(50), Step::Changed);
        assert_eq!(menu.progress(), (12, 12));
        assert_eq!(menu.press(MORE + 1), Step::Refused);
        assert_eq!(menu.press(CONTINUE), Step::Turned);
        assert_eq!(menu.press(0), Step::Refused, "aptitude hors de portée");
        assert_eq!(menu.press(CONTINUE), Step::Refused);
        assert_eq!(menu.press(1), Step::Changed);
        assert_eq!(menu.press(BACK), Step::Turned);
        assert_eq!(menu.picked, Some(8), "revenir ne perd pas le choix");
        assert_eq!(menu.press(CONTINUE), Step::Turned);
        assert_eq!(menu.press(CONTINUE), Step::Done);
    }

    #[test]
    fn a_full_sheet_or_no_open_perk_never_blocks() {
        let mut menu = LevelUp::new(Kind::Level, 4, 13, gauges(&[100, 98]), 100, vec![Pick { id: 1, open: false }]);
        assert_eq!(menu.points, 2);
        menu.hover(1);
        menu.adjust(9);
        assert_eq!(menu.press(CONTINUE), Step::Turned);
        assert_eq!(menu.press(CONTINUE), Step::Done);
    }
}
