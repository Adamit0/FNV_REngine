//! Réparer : un objet avec un autre (`repair_menu.xml`, touche R du Pip-Boy), ou contre des capsules chez un
//! marchand (`repair_services_menu.xml`).
//!
//! [`Mending`] ne touche à rien : l'application lit la machine, remplit les lignes, et fait ce qui est demandé.

use super::pipboy::{self, List, Row};
use super::tile::{Button, Placement, SystemColors, TileId, Tiles};
use crate::formats::esm::EsmContents;
use crate::render::ui::{DrawList, Rect};

const DO: usize = 20_000;
const ALL: usize = 20_001;
const EXIT: usize = 20_002;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wish {
    Nothing,
    /// La ligne choisie.
    Mend,
    MendAll,
    Close,
}

/// Une ligne : la pièce que l'on sacrifie, ou l'objet que le marchand remet en état.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub form: u32,
    pub name: String,
    /// Avant, et après.
    pub state: f32,
    pub fixed: f32,
    /// Ses dégâts ou son seuil, avant et après.
    pub figure: [f32; 2],
    pub worn: bool,
    /// Ce que demande le marchand.
    pub cost: i32,
}

pub struct Mending {
    /// Le marchand, ou zéro : on répare soi-même.
    pub merchant: u32,
    /// Ce que l'on répare soi-même, son nom et son état.
    pub item: u32,
    pub name: String,
    pub state: f32,
    pub skill: f32,
    pub caps: i32,
    /// « DÉG » ou « SD », pour la ligne choisie.
    pub weapon: bool,
    entries: Vec<Entry>,
    selected: usize,
    hovering: bool,
}

impl Mending {
    pub fn new(merchant: u32, item: u32, name: String) -> Self {
        Self { merchant, item, name, state: 1.0, skill: 0.0, caps: 0, weapon: false, entries: Vec::new(), selected: 0, hovering: false }
    }

    pub fn fill(&mut self, entries: Vec<Entry>) {
        self.selected = self.selected.min(entries.len().saturating_sub(1));
        self.entries = entries;
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn chosen(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    pub fn total(&self) -> i32 {
        self.entries.iter().map(|entry| entry.cost).sum()
    }

    pub fn step(&mut self, delta: i32) {
        self.hovering = false;
        let last = self.entries.len().saturating_sub(1) as i32;
        self.selected = (self.selected as i32 + delta).clamp(0, last) as usize;
    }

    pub fn hover(&mut self, hit: usize) {
        if hit < self.entries.len() {
            self.selected = hit;
            self.hovering = true;
        }
    }

    pub fn click(&mut self, hit: usize) -> Wish {
        match hit {
            DO => Wish::Mend,
            ALL => Wish::MendAll,
            EXIT => Wish::Close,
            _ => {
                self.hover(hit);
                Wish::Mend
            }
        }
    }
}

/// Les tuiles que les deux écrans ont en commun, sous des noms qui ne diffèrent que par leur préfixe.
struct Screen {
    root: TileId,
    rows: List,
    meter: &'static str,
    marker: &'static str,
    icon: TileId,
    before: [TileId; 2],
    after: [TileId; 2],
    gains: [TileId; 2],
    act: TileId,
    exit: TileId,
    stats: Option<TileId>,
    all: Option<TileId>,
}

impl Screen {
    fn build(tiles: &mut Tiles, file: &str, prefix: &str, template: &'static str, parts: [&'static str; 2], exit: &str) -> Option<Self> {
        let root = tiles.load_menu(file)?;
        let find = |name: &str| tiles.find(root, &format!("{prefix}_{name}"));
        Some(Self {
            rows: List::new(tiles, find("repairlist")?, template),
            meter: parts[0],
            marker: parts[1],
            icon: find("itemicon")?,
            before: [find("brokenitemhealth")?, find("brokenitemstat")?],
            after: [find("fixeditemhealth")?, find("fixeditemstat")?],
            gains: [find("healthimprovementtext")?, find("statimprovementtext")?],
            act: find("repairbutton")?,
            exit: find(exit)?,
            stats: find("statsdisplayrect"),
            all: find("repairallbutton"),
            root,
        })
    }

    fn draw(
        &mut self, tiles: &mut Tiles, list: &mut DrawList, colors: &SystemColors, esm: &EsmContents, mending: &Mending,
        placement: Placement,
    ) -> Vec<(Rect, usize)> {
        let rows: Vec<Row> = mending.entries.iter().map(|e| Row::new(pipboy::shorten(&e.name))).collect();
        self.rows.select(tiles, &rows, mending.selected, mending.hovering);
        for (&row, entry) in self.rows.items.iter().zip(&mending.entries) {
            if let Some(meter) = tiles.find(row, self.meter) {
                tiles.set(meter, "width", 60.0 * entry.state);
            }
            if let Some(marker) = tiles.find(row, self.marker) {
                tiles.set(marker, "visible", entry.worn);
            }
        }
        // On répare soi-même un seul objet ; chez le marchand, c'est la ligne qui change d'état.
        let chosen = mending.chosen();
        let before = if mending.merchant == 0 { mending.state } else { chosen.map_or(1.0, |e| e.state) };
        let figure = chosen.map_or([0.0; 2], |e| e.figure);
        let title = match mending.weapon {
            true => esm.text("sInventoryDamage", "DÉG"),
            false => esm.text("sInventoryDamageThreshold", "SD"),
        };
        let shown = [(self.before, before, figure[0]), (self.after, chosen.map_or(before, |e| e.fixed), figure[1])];
        for ([health, stat], state, figure) in shown {
            tiles.set(health, "visible", chosen.is_some());
            tiles.set(health, "user0", state);
            tiles.set(health, "_value", "");
            tiles.set(stat, "_Title", title.to_string());
            tiles.set(stat, "_Value", figure.round());
        }
        if let Some(entry) = chosen {
            tiles.set(self.gains[0], "string", format!("+{:.0}%", (entry.fixed - before).max(0.0) * 100.0));
            tiles.set(self.gains[1], "string", format!("+{:.0}", (figure[1].round() - figure[0].round()).max(0.0)));
        }
        let pictured = if mending.merchant == 0 { Some(mending.item) } else { chosen.map(|e| e.form) };
        pipboy::picture(tiles, self.icon, esm, pictured);
        // Le jeu ne montre ce bouton qu'à la manette. Chez le marchand il tomberait sur « Tout réparer » ;
        // seul, il en dit plus que rien.
        tiles.set(self.act, "visible", chosen.is_some() && mending.merchant == 0);
        if let Some(stats) = self.stats {
            tiles.set(stats, "visible", chosen.is_some());
        }
        // Chez le marchand, relever « Tout réparer » sur le même dessin que la liste.
        let spots = tiles.draw(self.root, list, colors, placement);
        let all = self.all.filter(|_| mending.merchant != 0)
            .and_then(|tile| spots.iter().find(|spot| spot.tile == tile))
            .and_then(|spot| spot.visible_rect());
        spots.iter()
            .filter_map(|spot| {
                let row = self.rows.items.iter().position(|&row| row == spot.tile);
                let button = [(self.act, DO), (self.exit, EXIT)].into_iter().find(|(tile, _)| *tile == spot.tile);
                Some((spot.visible_rect()?, row.or(button.map(|(_, code)| code))?))
            })
            .chain(all.map(|rect| (rect, ALL)))
            .collect()
    }
}

/// Les deux écrans, chargés une fois.
pub struct Panel {
    own: Screen,
    skill: TileId,
    service: Screen,
    vendor: TileId,
    caps: TileId,
    cost: TileId,
    all: TileId,
}

impl Panel {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let own = Screen::build(
            tiles, "repair_menu.xml", "rm", "RM_RepairListTemplate", ["rm_template_meter", "rm_template_itemmarker"], "cancelbutton",
        )?;
        let service = Screen::build(
            tiles, "repair_services_menu.xml", "rsm", "RSM_RepairListTemplate", ["rsm_template_meter", "rsm_template_itemmarker"], "donebutton",
        )?;
        tiles.button(own.root, "rm_cancelbutton", Button::B);
        tiles.button(service.root, "rsm_donebutton", Button::B);
        tiles.button(service.root, "rsm_repairallbutton", Button::X);
        // Les crochets encadrent, dans la liste complète du jeu, l'objet que l'on répare. La nôtre ne montre
        // que ce qui peut servir : il est au-dessus de la fiche, avec son image.
        for name in ["rm_leftbracket", "rm_rightbracket"] {
            if let Some(tile) = tiles.find(own.root, name) {
                tiles.set(tile, "visible", false);
            }
        }
        Some(Self {
            skill: tiles.find(own.root, "rm_headline_playerskillinfo")?,
            vendor: tiles.find(service.root, "rsm_vendorskilllabel")?,
            caps: tiles.find(service.root, "rsm_capslabel")?,
            cost: tiles.find(service.root, "rsm_repaircosttext")?,
            all: service.all?,
            own,
            service,
        })
    }

    pub fn draw(
        &mut self, tiles: &mut Tiles, list: &mut DrawList, colors: &SystemColors, esm: &EsmContents, mending: &Mending,
        placement: Placement,
    ) -> Vec<(Rect, usize)> {
        if mending.merchant == 0 {
            tiles.set(self.skill, "_Value", mending.skill.round());
            if let Some(title) = tiles.find(self.own.root, "rm_headline_title") {
                tiles.set(title, "_Title", pipboy::shorten(&mending.name));
            }
            return self.own.draw(tiles, list, colors, esm, mending, placement);
        }
        // Les deux boutons du marchand gardent les marges du cadre 1280 × 960.
        // Réduire ensemble le dessin et les cibles autour du centre du menu.
        let screen = tiles.screen();
        let scale = (screen.width / 1280.0).min(1.0);
        let margin = placement.scale * (1.0 - scale) * 0.5;
        let [x, y] = placement.origin;
        let placement = Placement {
            origin: [x + screen.width * margin, y + screen.height * margin],
            scale: placement.scale * scale,
            ..placement
        };
        tiles.set(self.vendor, "string", pipboy::shorten(&mending.name));
        tiles.set(self.caps, "string", format!("{} {}", esm.text("sInventoryCaps", "Caps."), mending.caps));
        let price = |setting: &str, usual: &str, amount: i32| esm.text(setting, usual).replace("%d", &amount.to_string());
        let cost = mending.chosen().map_or(0, |entry| entry.cost);
        tiles.set(self.cost, "string", price("sRepairCost", "Coût : %d capsules", cost));
        let total = mending.total();
        tiles.set(self.all, "string", price("sRepairAllItems", "Tout réparer (%d)", total));
        tiles.set(self.all, "target", !mending.entries.is_empty() && total <= mending.caps);
        self.service.draw(tiles, list, colors, esm, mending, placement)
    }
}

/// Ce que demande un marchand pour remettre un objet à neuf : la valeur qu'il regagne, fois `rate`
/// (`fItemRepairCostMult`, 2).
pub fn cost(value: i32, state: f32, rate: f32) -> i32 {
    let regained = value as f32 * (1.0 - super::script::worth(state));
    ((regained * rate).ceil() as i32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(form: u32, state: f32, cost: i32) -> Entry {
        Entry { form, name: format!("Objet {form}"), state, fixed: 1.0, figure: [8.0, 12.0], worn: form == 1, cost }
    }

    #[test]
    fn clipped_repair_rows_cannot_consume_a_spare_or_caps() {
        let mut library = crate::game::tile::Library::default();
        library.add_file("repair_menu.xml", br#"<menu name="Test">
            <template name="part"><hotrect name="piece">
                <target>&true;</target><clips>&true;</clips><width>100</width>
                <_verticalspacing>9</_verticalspacing><y><copy src="me()" trait="_y"/></y>
            </hotrect></template>
            <rect name="r_repairlist"><clipwindow>&true;</clipwindow><width>100</width><height>60</height></rect>
            <rect name="r_itemicon"/><rect name="r_repairbutton"/>
            <rect name="r_brokenitemhealth"/><rect name="r_brokenitemstat"/>
            <rect name="r_fixeditemhealth"/><rect name="r_fixeditemstat"/>
            <rect name="r_healthimprovementtext"/><rect name="r_statimprovementtext"/>
            <hotrect name="r_exit"><target>&true;</target><x>70</x><y>60</y><width>30</width><height>20</height></hotrect>
        </menu>"#);
        let mut tiles = Tiles::new(library);
        let mut screen = Screen::build(&mut tiles, "repair_menu.xml", "r", "part", ["meter", "marker"], "exit").unwrap();
        for merchant in [0, 7] {
            let mut m = Mending::new(merchant, 9, String::new());
            m.caps = 100;
            m.fill(vec![entry(1, 0.3, 10), entry(2, 0.4, 20), entry(3, 0.5, 30)]);
            let mut list = DrawList::default();
            let hits = screen.draw(&mut tiles, &mut list, &Default::default(), &EsmContents::default(), &m, Placement::default());
            let hit = |x, y| hits.iter().find(|(rect, _)| rect.contains([x, y])).map(|(_, i)| *i);
            assert_eq!(hit(50., 20.), Some(0));
            assert_eq!(hit(50., 70.), None);
            assert_eq!(hit(50., 90.), None);
            assert_eq!(m.click(hit(80., 70.).unwrap()), Wish::Close);
            assert_eq!(m.chosen().unwrap().form, 1);
            assert_eq!(m.click(hit(50., 50.).unwrap()), Wish::Mend);
            assert_eq!(m.chosen().unwrap().form, 2);
        }
    }

    #[test]
    fn repairs_cost_what_the_item_regains() {
        assert_eq!(cost(100, 1.0, 2.0), 1);
        assert_eq!(cost(100, 0.0, 2.0), 200);
        assert!(cost(100, 0.5, 2.0) > cost(100, 0.8, 2.0));
    }

    #[test]
    fn only_the_visible_part_of_repair_all_can_spend_caps() {
        let mut library = crate::game::tile::Library::default();
        for (prefix, file, exit) in [("rm", "repair_menu.xml", "cancelbutton"), ("rsm", "repair_services_menu.xml", "donebutton")] {
            let xml = format!(r#"<menu name="{prefix}">
                <rect name="{prefix}_repairlist"/><rect name="{prefix}_itemicon"/>
                <rect name="{prefix}_brokenitemhealth"/><rect name="{prefix}_brokenitemstat"/>
                <rect name="{prefix}_fixeditemhealth"/><rect name="{prefix}_fixeditemstat"/>
                <rect name="{prefix}_healthimprovementtext"/><rect name="{prefix}_statimprovementtext"/>
                <rect name="{prefix}_repairbutton"/><rect name="{prefix}_{exit}"/>
                <rect name="rm_headline_playerskillinfo"/><rect name="rsm_vendorskilllabel"/>
                <rect name="rsm_capslabel"/><rect name="rsm_repaircosttext"/>
                <rect name="clip"><clipwindow>&true;</clipwindow><width>90</width><height>30</height>
                    <hotrect name="rsm_repairallbutton"><clips>&true;</clips><width>90</width><height>80</height></hotrect>
                </rect>
            </menu>"#);
            library.add_file(file, xml.as_bytes());
        }
        let mut tiles = Tiles::new(library);
        let mut panel = Panel::build(&mut tiles).unwrap();
        let mut m = Mending::new(1, 0, String::new());
        m.fill(vec![entry(9, 0.3, 10)]);
        for caps in [9, 10, 0] {
            m.caps = caps;
            let hits = panel.draw(&mut tiles, &mut DrawList::default(), &Default::default(), &EsmContents::default(), &m, Placement::default());
            let all = |y| hits.iter().any(|(rect, code)| *code == ALL && rect.contains([40., y]));
            assert_eq!(all(15.), caps >= 10);
            assert!(!all(45.));
        }
    }

    #[test]
    fn the_choice_stays_in_the_list() {
        let mut mending = Mending::new(0, 9, "Pistolet".into());
        mending.step(1);
        assert_eq!(mending.chosen(), None);
        mending.fill(vec![entry(1, 0.5, 0), entry(2, 0.4, 0)]);
        mending.step(5);
        assert_eq!(mending.chosen().unwrap().form, 2);
        assert_eq!(mending.click(0), Wish::Mend);
        assert_eq!(mending.chosen().unwrap().form, 1);
        assert_eq!(mending.click(EXIT), Wish::Close);
        mending.step(1);
        mending.fill(vec![entry(1, 0.5, 0)]);
        assert_eq!(mending.chosen().unwrap().form, 1);
    }

    #[test]
    #[ignore]
    fn both_screens_of_the_game_answer_the_mouse() {
        use crate::{game::tile::Library, vfs::VirtualFileSystem};
        let vfs = std::sync::Arc::new(VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap());
        let settings = crate::render::world::game_settings(&vfs);
        let esm = EsmContents::default();
        let mut tiles = Tiles::new(Library::load(vfs, &settings, esm.texts.clone()));
        let mut panel = Panel::build(&mut tiles).unwrap();
        for (device, expected) in [
            (Some("Xbox"), ["(B)", "(B)", "(X)"]),
            (Some("DualSense"), ["(Rond)", "(Rond)", "(Carré)"]),
            (None, ["(E)", "(E)", "(A)"]),
        ] {
            tiles.button_hints(device);
            let buttons = [panel.own.exit, panel.service.exit, panel.all];
            assert_eq!(buttons.map(|id| tiles.get(id, "_PCButtonText").text()), expected);
        }
        for (merchant, expected) in [(0, vec![0, 1, DO, EXIT]), (7, vec![0, 1, ALL, EXIT])] {
            let mut mending = Mending::new(merchant, 9, "Pistolet".into());
            mending.caps = 100;
            mending.fill(vec![entry(1, 0.5, 20), entry(2, 0.4, 30)]);
            if merchant != 0 {
                let screen = tiles.screen();
                tiles.set_screen(crate::game::tile::ScreenInfo { width: 540.0, ..screen });
                let narrow = panel.draw(&mut tiles, &mut DrawList::default(), &Default::default(), &esm, &mending, Placement::default());
                for button in [ALL, EXIT] {
                    let rect = narrow.iter().find(|&&(_, id)| id == button).unwrap().0;
                    assert!(rect.x >= 0.0 && rect.right() <= 540.0);
                }
                tiles.set_screen(screen);
            }
            let hits = panel.draw(&mut tiles, &mut DrawList::default(), &Default::default(), &esm, &mending, Placement::default());
            let codes: std::collections::BTreeSet<usize> = hits.into_iter().map(|(_, code)| code).collect();
            assert_eq!(codes, expected.into_iter().collect(), "{merchant}");

            // La souris passe de la dernière à l'avant-dernière ligne avant le clic.
            mending.fill((1..=30).map(|i| entry(i, 0.5, 1)).collect());
            mending.step(29);
            let mut draw = |work: &Mending| panel.draw(
                &mut tiles, &mut DrawList::default(), &Default::default(), &esm, work, Placement::default(),
            );
            let r = draw(&mending).into_iter().find(|&(_, i)| i == 28).unwrap().0;
            let cursor = [r.x + r.width * 0.5, r.y + r.height * 0.5];
            mending.hover(28);
            let (_, hit) = draw(&mending).into_iter().find(|(rect, _)| rect.contains(cursor)).unwrap();
            assert_eq!(mending.click(hit), Wish::Mend);
            assert_eq!(mending.chosen().unwrap().form, 29);
        }
    }
}
