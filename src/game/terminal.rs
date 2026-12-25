//! Lecture des terminaux depuis `computers_menu.xml`.
//!
//! Une entrée peut porter du code — déverrouiller un coffre, couper des tourelles — et ne
//! s'afficher que sous condition. Le lecteur ne parle à la machine des scripts que pour ces deux
//! questions, et relit les conditions après chaque choix : ouvrir une porte depuis son terminal
//! remplace souvent « Ouvrir » par « Fermer ».

use crate::formats::esm::{EsmContents, Note, terminal::{Entry, Target}};
use crate::render::ui::{DrawList, Rect};
use super::pipboy::{List, Row, fit_label, fit_words};
use super::script::Machine;
use super::tile::{Placement, SystemColors, TileId, Tiles};

struct Folder {
    id: u32,
    rows: Vec<usize>,
    selected: usize,
}

pub struct Reader {
    /// La référence du terminal : c'est elle que les scripts et les conditions désignent.
    form: u32,
    current: Folder,
    parents: Vec<Folder>,
    reading: bool,
    page: usize,
    pages: usize,
}

impl Reader {
    pub fn open(esm: &EsmContents, machine: &mut Machine, form: u32) -> Option<Self> {
        let current = Self::folder(esm, machine, form, *esm.bases.get(&form)?, &[])?;
        Some(Self { form, current, parents: Vec::new(), reading: false, page: 0, pages: 1 })
    }

    /// Un répertoire et les entrées qui s'y montrent. `above` sont ceux qu'on a traversés : un lien
    /// qui y ramène ferait double emploi avec « Retour ».
    fn folder(esm: &EsmContents, machine: &mut Machine, form: u32, id: u32, above: &[u32]) -> Option<Folder> {
        let dir = esm.terminals.get(&id)?;
        let player = machine.player_form();
        let mut rows = Vec::new();
        for (i, entry) in dir.entries.iter().enumerate() {
            let show = match entry.target {
                Target::Note(n) => matches!(esm.notes.get(&n), Some(Note::Text(_))) || !entry.script.is_empty(),
                Target::Menu(m) => m != id && !above.contains(&m) && esm.terminals.contains_key(&m),
                Target::Reply => true,
            };
            if show && machine.holds(&entry.conditions, form, player) {
                rows.push(i);
            }
        }
        (!rows.is_empty() || !dir.welcome.trim().is_empty()).then_some(Folder { id, rows, selected: 0 })
    }

    /// Relit les conditions du répertoire courant.
    fn refresh(&mut self, esm: &EsmContents, machine: &mut Machine) {
        let above: Vec<u32> = self.parents.iter().map(|p| p.id).collect();
        let selected = self.current.selected;
        if let Some(folder) = Self::folder(esm, machine, self.form, self.current.id, &above) {
            self.current = folder;
            self.current.selected = selected.min(self.current.rows.len());
        }
    }

    fn entry<'a>(&self, esm: &'a EsmContents) -> Option<&'a Entry> {
        let f = &self.current;
        esm.terminals.get(&f.id)?.entries.get(*f.rows.get(f.selected)?)
    }

    fn in_list(&self) -> bool {
        !self.reading && !self.current.rows.is_empty()
    }

    pub fn hover(&mut self, i: usize) {
        if self.in_list() && i <= self.current.rows.len() {
            self.current.selected = i;
        }
    }

    pub fn step(&mut self, delta: isize) {
        if self.in_list() {
            self.current.selected = self.current.selected.saturating_add_signed(delta).min(self.current.rows.len());
        } else {
            self.page = self.page.saturating_add_signed(delta).min(self.pages - 1);
        }
    }

    /// Rend faux en quittant le répertoire racine. Une note longue se feuillette
    /// avant de revenir à la ligne depuis laquelle on l'a ouverte.
    pub fn confirm(&mut self, esm: &EsmContents, machine: &mut Machine) -> bool {
        if !self.in_list() {
            if self.page + 1 >= self.pages {
                return self.back(esm, machine);
            }
            self.page += 1;
        } else if let Some(entry) = self.entry(esm) {
            machine.run_terminal(self.current.id, self.current.rows[self.current.selected], self.form);
            // `ForceTerminalBack` : l'entrée agit, puis rend la page d'avant au lieu d'ouvrir la sienne. À la
            // racine, elle referme le terminal.
            if machine.terminal_steps_back() {
                return self.back(esm, machine);
            }
            match entry.target {
                Target::Menu(id) => {
                    let above: Vec<u32> =
                        self.parents.iter().map(|p| p.id).chain([self.current.id]).collect();
                    if let Some(next) = Self::folder(esm, machine, self.form, id, &above) {
                        self.parents.push(std::mem::replace(&mut self.current, next));
                    }
                }
                Target::Note(note) if entry.gives => {
                    machine.learn_note(note);
                    self.reading = true;
                }
                // Une commande sans réponse agit et laisse le menu à l'écran.
                Target::Reply if entry.reply.trim().is_empty() => self.refresh(esm, machine),
                _ => self.reading = true,
            }
        } else {
            return self.back(esm, machine);
        }
        true
    }

    pub fn back(&mut self, esm: &EsmContents, machine: &mut Machine) -> bool {
        self.page = 0;
        self.pages = 1;
        if self.reading {
            self.reading = false;
            self.refresh(esm, machine);
        } else if let Some(parent) = self.parents.pop() {
            self.current = parent;
            self.refresh(esm, machine);
        } else {
            return false;
        }
        true
    }
}

pub struct Panel {
    frame: TileId,
    header: TileId,
    name: TileId,
    server: TileId,
    welcome: TileId,
    line: TileId,
    folder: TileId,
    list: List,
    zone: TileId,
    text: TileId,
    result: TileId,
}

impl Panel {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let root = tiles.load_menu("computers_menu.xml")?;
        let frame = tiles.find(root, "computers_depth_rect")?;
        let folder = tiles.find(frame, "computers_file_directory")?;
        // Le XML prévoit douze lignes, mais le texte d'accueil peut à lui
        // seul en prendre neuf. La liste défile dans la hauteur restante.
        tiles.set(folder, "height", tiles.num(frame, "height"));
        let id = |name: &str| tiles.find(frame, &format!("computers_{name}"));
        let background = id("background")?;
        let cursor = id("cursor")?;
        let fill = tiles.find(folder, "lb_highlight_box")?;
        let panel = Self {
            frame,
            header: id("header1")?,
            name: id("header2")?,
            server: id("server")?,
            welcome: id("welcome")?,
            line: id("separator")?,
            folder,
            list: List::new(tiles, folder, "computers_file_template"),
            zone: id("display_zone")?,
            text: id("display_zone_text")?,
            result: id("result_text")?,
        };
        tiles.library.font(tiles.font_index(panel.text))?;
        tiles.set(background, "x", 0.0);
        tiles.set(fill, "filename", tiles.get(cursor, "filename"));
        tiles.set(fill, "brightness", tiles.num(root, "brightness"));
        for name in ["intro_welcome", "intro_logon", "intro_enterpw", "intro_pwdisplay"] {
            if let Some(tile) = tiles.find(frame, &format!("computers_{name}")) {
                tiles.set(tile, "visible", false);
            }
        }
        for tile in [panel.header, panel.name, panel.server] {
            tiles.set(tile, "x", tiles.num(panel.welcome, "x"));
        }
        tiles.set(frame, "systemcolor", super::tile::draw::TERMINAL);
        tiles.set(panel.result, "visible", true);
        Some(panel)
    }

    pub fn draw(
        &mut self, tiles: &mut Tiles, list: &mut DrawList, colors: &SystemColors, esm: &EsmContents, reader: &mut Reader,
    ) -> Vec<(Rect, usize)> {
        let f = &reader.current;
        let dir = &esm.terminals[&f.id];
        let menu = reader.in_list();
        let back = esm.text("sComputersBack", "Retour");
        let exit = if reader.parents.is_empty() { esm.text("sExit", "Quitter") } else { back };
        tiles.set(self.header, "string", esm.text("sComputersHeader1", ""));
        let name = esm.names.get(&f.id).map_or("", String::as_str);
        let room = tiles.num(self.frame, "width") - tiles.num(self.name, "x") * 1.5;
        tiles.set(self.name, "string", fit_label(tiles, self.name, name, room));
        tiles.set(self.server, "string", esm.text(&format!("sTerminalServerText{}", u16::from(dir.server) + 1), ""));
        for tile in [self.welcome, self.line, self.folder] {
            tiles.set(tile, "visible", menu);
        }
        tiles.set(self.zone, "visible", !menu);
        tiles.set(self.text, "visible", !menu);
        if menu {
            let rows: Vec<_> = f.rows.iter().map(|&i| dir.entries[i].label.as_str())
                .chain([exit]).map(|s| {
                    let label = fit_label(tiles, self.name, s, tiles.num(self.folder, "width") - 10.0);
                    Row::new("").with("user0", label)
                }).collect();
            // Un accueil de quatorze lignes (0x001645E1) ne laisserait aucune place aux choix : il
            // perd alors ses lignes vides, puis sa fin, jusqu'à en laisser trois.
            let mut text = fit_words(tiles, self.welcome, dir.welcome.trim());
            self.list.fill(tiles, &rows, f.selected);
            let wanted: f32 = self.list.items.iter().take(3).map(|&item| tiles.num(item, "height")).sum();
            let mut squeezed = false;
            let height = loop {
                tiles.set(self.welcome, "string", text.as_str());
                let height = tiles.num(self.result, "y") - tiles.num(self.folder, "y");
                if height >= wanted {
                    break height;
                }
                if !squeezed {
                    squeezed = true;
                    let font = tiles.library.font(tiles.font_index(self.welcome)).unwrap();
                    let lines = font.wrap(&text, tiles.num(self.welcome, "wrapwidth"));
                    text = lines.into_iter().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n");
                } else if let Some((kept, _)) = text.trim_end_matches('…').rsplit_once('\n') {
                    text = format!("{kept}…");
                } else {
                    break height;
                }
            };
            tiles.set(self.folder, "height", height);
            self.list.fill(tiles, &rows, f.selected);
            // Le gabarit compare le haut de la ligne à celui de la sélection.
            if let Some(&item) = self.list.items.get(f.selected) {
                tiles.set(self.folder, "_highlight_y", tiles.num(item, "y"));
            }
            for &item in &self.list.items {
                let y = tiles.num(item, "y");
                tiles.set(item, "visible", y >= 0.0 && y + tiles.num(item, "height") <= height);
            }
            tiles.set(self.result, "string", "Haut / bas   Entrée   Échap");
        } else {
            let body = if let Some(entry) = reader.entry(esm) {
                tiles.set(self.name, "string", fit_label(tiles, self.name, &entry.label, room));
                if let Target::Note(id) = entry.target && let Some(Note::Text(text)) = esm.notes.get(&id) {
                    text
                } else {
                    &entry.reply
                }
            } else {
                &dir.welcome
            };
            // Mesurer le texte entier avant d'appliquer la limite de lignes
            // du XML. Sinon on ne voit jamais la suite d'une note longue.
            let font = tiles.library.font(tiles.font_index(self.text)).unwrap();
            let lines = font.wrap(&fit_words(tiles, self.text, body.trim_end()), tiles.num(self.text, "wrapwidth"));
            let count = tiles.num(self.text, "wraplines").max(1.0) as usize;
            reader.pages = lines.len().div_ceil(count).max(1);
            reader.page = reader.page.min(reader.pages - 1);
            let start = reader.page * count;
            tiles.set(self.text, "string", lines[start..(start + count).min(lines.len())].join("\n"));
            let label = if reader.reading { back } else { exit };
            let footer = if reader.pages > 1 {
                format!("Page {} / {}   (gauche / droite)   Échap  {label}", reader.page + 1, reader.pages)
            } else {
                format!("Échap  {label}")
            };
            tiles.set(self.result, "string", footer);
            tiles.set(self.zone, "height", tiles.num(self.result, "y") - tiles.num(self.zone, "y"));
        }

        let width = tiles.num(self.frame, "width");
        let screen = tiles.screen();
        let height = tiles.num(self.frame, "height");
        let scale = (screen.width / width).min(screen.height / height);
        let origin = [(screen.width - width * scale) * 0.5, (screen.height - height * scale) * 0.5];
        let hot = tiles.draw(self.frame, list, colors, Placement { origin, scale, alpha: 1.0 });
        if menu {
            super::talk::hot_rows(Some(&self.list), &hot)
        } else {
            hot.iter().filter(|s| s.tile == self.zone).map(|s| (s.rect, 0)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{self, terminal::Directory};

    #[test]
    fn only_readable_links_survive_and_back_keeps_the_selection() {
        let mut data = EsmContents::default();
        data.bases.extend([(1, 10), (2, 10), (3, 10)]);
        let folder = |targets: &[Target]| Directory {
            entries: targets.iter().map(|&target| Entry {
                label: "Choix".into(), reply: "Avis".into(), target, ..Default::default()
            }).collect(),
            ..Default::default()
        };
        data.terminals.insert(10, folder(&[Target::Reply, Target::Menu(11), Target::Menu(12)]));
        data.terminals.insert(11, folder(&[Target::Menu(10), Target::Menu(11), Target::Note(7), Target::Note(8)]));
        data.notes.insert(7, Note::Image("image.dds".into()));
        data.notes.insert(8, Note::Text("Page".into()));

        let m = &mut Machine::load(&data);
        let mut reader = Reader::open(&data, m, 1).unwrap();
        assert_eq!(reader.current.rows, [0, 1]);
        reader.step(1);
        assert!(reader.confirm(&data, m));
        assert_eq!(reader.current.rows, [3]);
        assert!(reader.confirm(&data, m) && reader.reading);
        assert!(reader.back(&data, m) && !reader.reading);
        assert!(reader.back(&data, m));
        assert_eq!(reader.current.selected, 1);
        reader.step(1);
        assert!(!reader.confirm(&data, m));
    }

    /// Une entrée agit, et ce qu'elle change décide de ce que le menu propose ensuite.
    #[test]
    fn a_choice_runs_its_code_and_the_menu_is_read_again() {
        use crate::formats::esm::dialogue::{Compare, Condition, Operand, RunOn};
        let mut data = EsmContents::default();
        data.bases.insert(1, 10);
        data.forms_by_name.insert("caps001".into(), 15);
        let holds = |compare| Condition {
            compare, or: false, operand: Operand::Number(0.0), function: 47, params: [15, 0], run_on: RunOn::Target,
        };
        let entry = |label: &str, script: &str, compare| Entry {
            label: label.into(), script: script.into(), conditions: vec![holds(compare)], ..Default::default()
        };
        data.terminals.insert(10, Directory {
            entries: vec![
                entry("Prendre", "player.AddItem Caps001 5", Compare::Equal),
                entry("Rendre", "player.RemoveItem Caps001 5", Compare::Greater),
            ],
            ..Default::default()
        });
        let m = &mut Machine::load(&data);
        let mut reader = Reader::open(&data, m, 1).unwrap();
        assert_eq!(reader.current.rows, [0]);
        assert!(reader.confirm(&data, m) && !reader.reading);
        assert_eq!(m.player().inventory.get(&15), Some(&5));
        assert_eq!(reader.current.rows, [1]);
        reader.confirm(&data, m);
        assert_eq!(reader.current.rows, [0]);
    }

    #[test]
    #[ignore]
    fn installed_terminal_lists_and_pages_use_the_game_tiles() {
        use crate::{game::tile::Library, vfs::VirtualFileSystem};
        let vfs = std::sync::Arc::new(VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap());
        let settings = crate::render::world::game_settings(&vfs);
        let data = esm::load(&vfs.data_path().join(crate::DEFAULT_ESM)).unwrap();
        let mut tiles = Tiles::new(Library::load(vfs, &settings, data.texts.clone()));
        let mut panel = Panel::build(&mut tiles).unwrap();
        let mut list = DrawList::default();
        let mut long = false;
        let m = &mut Machine::load(&data);
        for &form in data.bases.keys() {
            let Some(mut reader) = Reader::open(&data, m, form) else { continue };
            if !reader.in_list() {
                continue;
            }
            for i in 0..=reader.current.rows.len() {
                // Lire une note peut en retirer l'entrée : elle a servi.
                if i > reader.current.rows.len() {
                    break;
                }
                reader.hover(i);
                list.clear();
                let hits = panel.draw(&mut tiles, &mut list, &Default::default(), &data, &mut reader);
                assert!(
                    hits.iter().any(|(r, row)| *row == i && r.width > 0. && r.height > 0.),
                    "terminal 0x{form:08X}, ligne {i} sur {}", reader.current.rows.len()
                );
                if !matches!(reader.entry(&data).map(|e| e.target), Some(Target::Note(_))) {
                    continue;
                }
                assert!(reader.confirm(&data, m));
                loop {
                    list.clear();
                    panel.draw(&mut tiles, &mut list, &Default::default(), &data, &mut reader);
                    assert!(!tiles.get(panel.text, "string").text().trim().is_empty());
                    long |= reader.pages > 1;
                    assert!(reader.confirm(&data, m));
                    if !reader.reading {
                        break;
                    }
                }
                assert_eq!(reader.current.selected, i);
            }
        }
        assert!(long);
    }
}
