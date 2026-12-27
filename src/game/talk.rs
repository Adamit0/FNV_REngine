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
    /// Le message qui a posé la question, pour la relire dans la langue de la partie.
    pub form: u32,
    pub title: String,
    pub text: String,
    pub buttons: Vec<String>,
    pub selected: usize,
    pub page: usize,
    /// Le visage du Vault Boy à gauche du texte, ou rien.
    pub icon: String,
}

impl MessageView {
    pub fn from_message(esm: &crate::formats::esm::EsmContents, id: u32) -> Option<Self> {
        let entry = esm.message_boxes.get(&id)?;
        // Le corps (DESC) et le titre (FULL) sont indépendants. Quand il n'y a
        // qu'un titre, il tient lieu de question, comme pour le choix du sexe.
        let (title, text) = match esm.messages.get(&id) {
            Some(body) => (control_labels(esm, &entry.title), control_labels(esm, body)),
            None => (String::new(), control_labels(esm, &entry.title)),
        };
        // Sans ITXT la boîte attend tout de même une réponse, de rang zéro.
        let buttons = if entry.buttons.is_empty() {
            vec![esm.text("sOK", "OK").to_owned()]
        } else {
            entry.buttons.iter().map(|s| control_labels(esm, s)).collect()
        };
        Some(Self { form: id, title, text, buttons, ..Self::default() })
    }
}

/// Les MESG citent une commande par son nom, avec ou sans tiret. Les touches
/// physiques du jeu sont fixes, leur gravure dépend de la langue du clavier
/// (le GMST sKBW vaut par exemple Z en français). Jamais de seconde expansion.
pub fn control_labels(esm: &crate::formats::esm::EsmContents, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive(';') {
        let Some((prefix, name)) = part.strip_suffix(';').and_then(|s| s.rsplit_once('&')) else {
            out.push_str(part);
            continue;
        };
        let key = name.strip_prefix('-').unwrap_or(name).to_ascii_lowercase();
        let label = match key.as_str() {
            "suactnforward" => esm.text("sKBW", "W"),
            "suactnback" => esm.text("sKBS", "S"),
            "suactnsldleft" => esm.text("sKBA", "A"),
            "suactnsldright" => esm.text("sKBD", "D"),
            "suactnactivate" | "skbe" => esm.text("sKBE", "E"),
            "suactntogglepov" | "skbf" => esm.text("sKBF", "F"),
            "suactnrdyitem" => esm.text("sKBR", "R"),
            "suactnmenumode" => esm.text("sKBTab", "Tab"),
            "suactnquicksave" => esm.text("sKBF5", "F5"),
            "suactnquickload" => esm.text("sKBF9", "F9"),
            "suactnjump" | "skbspace" => esm.text("sKBSpace", "Space"),
            "suactnrun" => esm.text("sKBLShift", "Shift"),
            "suactnvats" => esm.text("sKBV", "V"),
            "suactnuse" | "smouseleftbutton" => esm.text("sMouseLeftButton", "LMB"),
            "smouserightbutton" => esm.text("sMouseRightButton", "RMB"),
            "sdevicemouse" => esm.text(&key, "Mouse"),
            "sxbabtn" => esm.text(&key, "A"),
            "sxbbbtn" => esm.text(&key, "B"),
            "sxbxbtn" => esm.text(&key, "X"),
            "sxblstick" => esm.text(&key, "LS"),
            "sxbrstick" => esm.text(&key, "RS"),
            "sxbrbumper" => esm.text(&key, "RB"),
            "sxbdpad" => esm.text(&key, "D-Pad"),
            "sxbdpadup" => esm.text(&key, "D-Pad Up"),
            // Une action sans touche dans le moteur garde son nom, sans crochets.
            _ if key.starts_with("suactn") && esm.texts.get(&key).is_some_and(|s| !s.is_empty()) => {
                out.push_str(prefix);
                out.push_str(&esm.texts[&key]);
                continue;
            }
            _ => "",
        };
        if label.is_empty() {
            out.push_str(part);
        } else {
            out.push_str(prefix);
            out.push('[');
            out.push_str(label);
            out.push(']');
        }
    }
    out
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
    pub pages: usize,
    panel: Option<TileId>,
    title: Option<TileId>,
    text: Option<TileId>,
    icon: Option<TileId>,
    buttons: Option<(TileId, List)>,
}

impl MessageScreen {
    pub fn build(tiles: &mut Tiles) -> Option<MessageScreen> {
        let root = tiles.load_menu("message_menu.xml")?;
        // Le XML centre le cadre et borne les dimensions, mais laisse la
        // largeur du cadre et la taille de la liste au code.
        let width = tiles.num(root, "_MaxMenuWidth");
        let panel = tiles.find(root, "MM_MainRect");
        if let Some(panel) = panel {
            tiles.set(panel, "width", width);
        }
        let buttons = tiles.find(root, "MM_ButtonList").map(|id| {
            tiles.set(id, "width", width - 2.0 * tiles.num(root, "_horbuf"));
            (id, List::new(tiles, id, "MM_ButtonTemplate"))
        });
        Some(MessageScreen {
            root,
            pages: 1,
            panel,
            title: tiles.find(root, "MM_Title"),
            text: tiles.find(root, "MM_MessageText"),
            icon: tiles.find(root, "MM_MessageIcon"),
            buttons,
        })
    }

    pub fn update(&mut self, tiles: &mut Tiles, view: &MessageView) {
        tiles.set(self.root, "visible", true);
        if let Some(title) = self.title {
            tiles.set(title, "string", view.title.as_str());
            tiles.set(title, "visible", !view.title.is_empty());
        }
        if let Some(icon) = self.icon {
            tiles.set(icon, "filename", view.icon.as_str());
            tiles.set(icon, "visible", !view.icon.is_empty());
        }
        if let Some(text) = self.text {
            tiles.set(text, "string", view.text.as_str());
        }
        if let Some((id, list)) = self.buttons.as_mut() {
            let rows: Vec<Row> = view.buttons.iter().map(Row::new).collect();
            list.fill(tiles, &rows, view.selected);
            let height: f32 = list.items.iter().map(|&item| tiles.num(item, "height")).sum();
            // La limite du gabarit MM_ButtonList vaut 420 unités.
            tiles.set(*id, "height", height.min(420.0));
            list.fill(tiles, &rows, view.selected);
        }
        self.pages = 1;
        self.paginate(tiles, view.page);
    }

    /// Les explications les plus longues poussent les boutons hors de
    /// l'écran. Réserver leur place et couper entre deux lignes de la police
    /// du jeu. Changer de page ne répond jamais à la question du script.
    fn paginate(&mut self, tiles: &mut Tiles, page: usize) {
        let (Some(panel), Some(text)) = (self.panel, self.text) else { return };
        let height = tiles.num(panel, "height");
        let room = tiles.screen().height - 2.0 * (tiles.screen().crop[1] + tiles.num(self.root, "_verbuf"));
        if height <= room {
            return;
        }
        let Some(font) = tiles.library.font(tiles.font_index(text)) else { return };
        let lines = tiles.text_lines(text, font);
        let available = room - (height - tiles.num(text, "height"));
        let count = ((available / font.line_height).floor() - 1.0).max(1.0) as usize;
        if lines.len() <= count {
            return;
        }
        self.pages = lines.len().div_ceil(count);
        let page = page.min(self.pages - 1);
        let start = page * count;
        let body = lines[start..(start + count).min(lines.len())].join("\n");
        let hint = format!("Page {} / {}   (gauche / droite)", page + 1, self.pages);
        tiles.set(text, "string", format!("{body}\n{hint}"));
    }

    pub fn hot(&self, hot: &[HotSpot]) -> Vec<(Rect, usize)> {
        hot_rows(self.buttons.as_ref().map(|(_, list)| list), hot)
    }
}

/// La saisie du nom (`menus\dialog\texteditmenu.xml`), ouverte par `GetPlayerName`.
pub struct NameScreen {
    pub root: TileId,
    text: Option<TileId>,
    ok: Option<TileId>,
}

impl NameScreen {
    pub fn build(tiles: &mut Tiles) -> Option<NameScreen> {
        let root = tiles.load_menu("texteditmenu.xml")?;
        Some(NameScreen {
            root,
            text: tiles.find(root, "textedit_text"),
            ok: tiles.find(root, "textedit_button_ok"),
        })
    }

    pub fn ok_rect(&self, hot: &[HotSpot]) -> Option<Rect> {
        let ok = self.ok?;
        hot.iter().find(|spot| spot.tile == ok).map(|spot| spot.rect)
    }

    pub fn update(&mut self, tiles: &mut Tiles, name: &str) {
        tiles.set(self.root, "visible", true);
        if let Some(text) = self.text {
            // Le curseur du jeu est un trait bas qui suit le texte.
            tiles.set(text, "string", format!("{name}_"));
        }
    }
}

pub(super) fn hot_rows(list: Option<&List>, hot: &[HotSpot]) -> Vec<(Rect, usize)> {
    let Some(list) = list else { return Vec::new() };
    hot.iter()
        .filter_map(|spot| Some((spot.visible_rect()?, list.items.iter().position(|&item| item == spot.tile)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{self, EsmContents, MessageBox};

    #[test]
    fn only_the_drawn_part_of_a_list_row_can_be_chosen() {
        use crate::{game::tile::{Library, Placement}, render::ui::DrawList};
        let mut library = Library::default();
        library.add_file("list.xml", br#"<menu name="items">
            <rect name="box"><width>80</width><height>42</height><clipwindow>&true;</clipwindow></rect>
            <template name="line"><hotrect name="slot">
                <target>&true;</target><clips>&true;</clips><width>80</width>
                <y><copy src="me()" trait="_y"/></y>
            </hotrect></template>
        </menu>"#);
        let mut tiles = Tiles::new(library);
        let root = tiles.load_menu("list.xml").unwrap();
        let mut list = List::new(&tiles, tiles.find(root, "box").unwrap(), "line");
        list.fill(&mut tiles, &[Row::new("A"), Row::new("B"), Row::new("C")], 0);
        let hot = tiles.draw(root, &mut DrawList::default(), &Default::default(), Placement::default());
        let hits = hot_rows(Some(&list), &hot);
        let hit = |y| hits.iter().find(|(r, _)| r.contains([5., y])).map(|&(_, i)| i);
        assert_eq!(hit(15.), Some(0));
        assert_eq!(hit(35.), Some(1));
        assert_eq!(hit(50.), None); // partie masquée de la deuxième ligne
        assert_eq!(hit(75.), None); // troisième ligne masquée
    }

    #[test]
    fn controls_use_local_key_names_even_when_adjacent() {
        let mut esm = EsmContents::default();
        esm.texts.insert("skbw".into(), "Z".into());
        esm.texts.insert("skba".into(), "Q".into());
        esm.messages.insert(7, "Déplacer &-sUActnForward;&suactnsldLEFT; et &sUActnMenuMode;.".into());
        esm.message_boxes.insert(7, MessageBox {
            title: "&sKbF;".into(),
            buttons: vec!["Valider &-sUActnActivate;".into()],
        });
        let view = MessageView::from_message(&esm, 7).unwrap();
        assert_eq!(view.title, "[F]");
        assert_eq!(view.text, "Déplacer [Z][Q] et [Tab].");
        assert_eq!(view.buttons, ["Valider [E]"]);
        assert!(esm.messages[&7].contains("&-sUActnForward;"));
    }

    #[test]
    fn unbound_actions_and_unrelated_text_are_not_keys() {
        let mut esm = EsmContents::default();
        esm.texts.insert("suactngrab".into(), "Saisir".into());
        esm.texts.insert("skbspace".into(), "&skbf;".into());
        let line = "Été & hiver &sUActnGrab; &inconnu; &skbspace; &sUActnUse";
        assert_eq!(control_labels(&esm, line), "Été & hiver Saisir &inconnu; [&skbf;] &sUActnUse");
    }

    #[test]
    fn a_notice_without_buttons_waits_for_the_local_confirmation() {
        let mut esm = EsmContents::default();
        esm.texts.insert("sok".into(), "Compris".into());
        esm.messages.insert(7, "Texte complet".into());
        esm.message_boxes.insert(7, MessageBox { title: "Conseil".into(), buttons: vec![] });
        let view = MessageView::from_message(&esm, 7).unwrap();
        assert_eq!((view.title.as_str(), view.text.as_str()), ("Conseil", "Texte complet"));
        assert_eq!(view.buttons, ["Compris"]);
        assert_eq!(view.selected, 0);
        assert!(MessageView::from_message(&esm, 8).is_none());
    }

    #[test]
    fn a_title_alone_keeps_the_question_and_button_numbers() {
        let mut esm = EsmContents::default();
        esm.message_boxes.insert(8, MessageBox {
            title: "Partir ?".into(),
            buttons: vec!["Attendre".into(), "Partir".into()],
        });
        let view = MessageView::from_message(&esm, 8).unwrap();
        assert_eq!(view.text, "Partir ?");
        assert!(view.title.is_empty());
        assert_eq!(view.buttons, ["Attendre", "Partir"]);
    }

    #[test]
    #[ignore = "demande les données du jeu"]
    fn installed_message_buttons_can_be_clicked() {
        use crate::game::tile::Library;
        use crate::render::ui::DrawList;
        use crate::vfs::VirtualFileSystem;

        let vfs = std::sync::Arc::new(VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap());
        let settings = crate::render::world::game_settings(&vfs);
        let path = vfs.data_path().join(crate::DEFAULT_ESM);
        let esm = esm::load_groups(&path, Some(&[b"GMST", b"MESG"])).unwrap();
        let mut tiles = Tiles::new(Library::load(vfs, &settings, esm.texts.clone()));
        let mut screen = MessageScreen::build(&mut tiles).unwrap();
        for (key, count) in [("cgtutorialrepair", 1), ("vcg01choosesexmessage", 2)] {
            let view = MessageView::from_message(&esm, esm.forms_by_name[key]).unwrap();
            screen.update(&mut tiles, &view);
            let hits = tiles.draw(screen.root, &mut DrawList::default(), &Default::default(), Default::default());
            let buttons = screen.hot(&hits);
            assert_eq!(buttons.len(), count);
            for (rect, i) in &buttons {
                assert!(rect.width > 0.0 && rect.height > 0.0 && *i < count);
                assert!(rect.x >= 0.0 && rect.right() <= 1280.0 && rect.y >= 0.0 && rect.bottom() <= 960.0);
            }
        }

        let mut view = MessageView::from_message(&esm, esm.forms_by_name["cgtutorialrepair"]).unwrap();
        view.text = "Un conseil. ".repeat(200);
        screen.update(&mut tiles, &view);
        assert!(screen.pages > 1);
        let mut words = 0;
        for page in 0..screen.pages {
            view.page = page;
            screen.update(&mut tiles, &view);
            let text = tiles.get(screen.text.unwrap(), "string").text();
            words += text.matches("conseil.").count();
            let panel = screen.panel.unwrap();
            assert!(tiles.num(panel, "height") <= tiles.screen().height);
        }
        assert_eq!(words, 200);

        let mut name = NameScreen::build(&mut tiles).unwrap();
        name.update(&mut tiles, "Éloïse");
        assert!(name.ok_rect(&[]).is_none());
        for width in [1280.0, 1920.0] {
            tiles.set_screen(crate::game::tile::ScreenInfo { width, ..Default::default() });
            let hits = tiles.draw(name.root, &mut DrawList::default(), &Default::default(), Default::default());
            let ok = name.ok_rect(&hits).unwrap();
            assert!(ok.width > 0.0 && ok.height > 0.0);
            assert!(ok.x >= 0.0 && ok.right() <= width && ok.y >= 0.0 && ok.bottom() <= tiles.screen().height);
        }
    }
}
