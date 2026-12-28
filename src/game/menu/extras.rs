//! Rubriques secondaires et fonds de StartMenu. Le défilement suit l'horloge
//! de l'interface, même lorsque la simulation est suspendue.
use super::{Action, Align, Color, DrawList, Entry, EsmContents, FontId, Ini, Menu, Rect, Screen};
use crate::vfs::VirtualFileSystem;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    #[default]
    Root,
    Credits,
    Downloads,
    Help,
    Leave,
}

const CURSOR: &str = r"textures\interface\icons\misc\glow_cursor.dds";
const PAUSE: [&str; 3] = [
    r"textures\interface\pause\pausescreen01.dds",
    r"textures\interface\pause\pausescreendarken01.dds",
    r"textures\interface\loading\loading_glare.dds",
];

#[derive(Default)]
pub(super) struct Extras {
    pub page: Page,
    pub elapsed: f32,
    interval: f32,
    posters: Vec<String>,
    pause: bool,
    cursor: bool,
    scroll: f32,
    speed: f32,
    credits: Vec<Credit>,
    plugins: Vec<String>,
}

impl Menu {
    pub fn load_extras(&mut self, vfs: &VirtualFileSystem, ini: &Ini, esm: &EsmContents) {
        let data = vfs.data_path();
        let number = |section, key, fallback| {
            let v = ini.float(section, key, fallback);
            if v.is_finite() { v.max(0.) } else { fallback }
        };
        let mut extras = Extras {
            speed: number("Menu", "fCreditsScrollSpeed", 40.),
            interval: number("Loading", "fMainMenuBkgdUpdateInterval", 10.),
            cursor: vfs.exists(CURSOR),
            pause: PAUSE.iter().all(|p| vfs.exists(p)),
            ..Default::default()
        };
        // Les .esm et les textes libres de Data ne sont pas indexés comme textures.
        let mut text = data.join("credits.txt");
        let missing = matches!(text.try_exists(), Ok(false));
        for file in std::fs::read_dir(data).into_iter().flatten().flatten() {
            let path = file.path();
            // Le nom exact d'abord, sinon la première variante régulière dans
            // l'ordre lexical. Les majuscules ASCII précèdent les minuscules.
            if missing && file.file_name().eq_ignore_ascii_case("credits.txt")
                && file.file_type().is_ok_and(|t| t.is_file()) && path < text
            {
                text = path;
                continue;
            }
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("esm"))
                && !file.file_name().eq_ignore_ascii_case(crate::DEFAULT_ESM)
                && path.is_file()
            {
                extras
                    .plugins
                    .push(file.file_name().to_string_lossy().into_owned());
            }
        }
        extras.plugins.sort_unstable();
        if let Ok(bytes) = std::fs::read(text).or_else(|_| vfs.read("credits.txt")) {
            let (text, _, _) = encoding_rs::WINDOWS_1252.decode(&bytes);
            extras.credits = credits(&text);
        }

        let first = ini
            .get("Loading", "sMainMenuBackground")
            .unwrap_or("main_background");
        let title = format!(r"textures\interface\main\{first}.dds");
        let limit = number("Loading", "iMaxScreens_MainMenu", 20.).clamp(1., 64.) as usize;
        let art = [
            title,
            r"textures\interface\main\main_background.dds".into(),
            r"textures\interface\loading\loading_magazines01.dds".into(),
            r"textures\interface\loading\loading_billboard06.dds".into(),
        ];
        let images = esm
            .load_screens
            .iter()
            .map(|s| format!(r"textures\{}", s.texture.to_ascii_lowercase()))
            .filter(|path| path.starts_with(r"textures\interface\loading\loading_"));
        for path in art.into_iter().chain(images) {
            if extras.posters.len() == limit {
                break;
            }
            if vfs.exists(&path) && !extras.posters.contains(&path) {
                extras.posters.push(path);
            }
        }
        self.extras = extras;
    }

    pub fn draw_cursor(&self, list: &mut DrawList, [x, y]: [f32; 2]) -> bool {
        if !matches!(self.screen, Screen::Main | Screen::Pause) || !self.extras.cursor {
            return false;
        }
        let Some(ui) = &self.interface else {
            return false;
        };
        // La pointe se trouve à (8, 8) dans l'image, le reste est le halo.
        list.image(
            Rect::new(x - 9., y - 9., 36., 72.),
            CURSOR,
            ui.colors.main_menu,
        );
        true
    }

    pub fn open_page(&mut self, page: Page) {
        let previous = self.extras.page;
        self.extras.page = page;
        self.extras.scroll = 0.;
        self.hot.clear();
        self.focused = page == Page::Leave;
        self.selected = match (page, previous) {
            (Page::Leave, _) => 2, // Retour par défaut, même en cas de double validation.
            (Page::Root, Page::Credits | Page::Help) => 4,
            (Page::Root, Page::Downloads | Page::Leave) => 5,
            _ => 0,
        };
    }

    pub(crate) fn start_menu_root(&self) -> bool {
        matches!(self.screen, Screen::Main | Screen::Pause) && self.extras.page == Page::Root
    }

    pub fn back_page(&mut self) -> bool {
        if self.extras.page == Page::Root {
            return false;
        }
        self.open_page(Page::Root);
        true
    }

    pub fn scroll_page(&mut self, delta: f32) -> bool {
        let e = &mut self.extras;
        let max = match e.page {
            Page::Credits => e.credits.last().map_or(0., |c| c.y + 180.),
            Page::Downloads => (e.plugins.len() as f32 * 48. - 600.).max(0.),
            _ => return false,
        };
        e.scroll = (e.scroll + delta).clamp(0., max);
        true
    }

    pub fn advance(&mut self, dt: f32) {
        if self.screen == Screen::Loading && dt.is_finite() {
            self.loading_time = (self.loading_time + dt.max(0.)) % super::LoadingMenu::PERIOD;
            return;
        }
        if !matches!(self.screen, Screen::Main | Screen::Pause) || !dt.is_finite() {
            return;
        }
        let e = &mut self.extras;
        if self.screen == Screen::Main && e.interval > 0. && e.posters.len() > 1 {
            e.elapsed = (e.elapsed + dt) % (e.posters.len() as f32 * e.interval);
        }
        if e.page == Page::Credits {
            e.scroll += dt * e.speed;
            if e.credits.last().is_none_or(|c| e.scroll > c.y + 360.) {
                self.back_page();
            }
        }
    }
}

impl Extras {
    pub(super) fn entry(&self, label: String, page: Page) -> Entry {
        if page == Page::Credits && self.credits.is_empty()
            || page == Page::Downloads && self.plugins.is_empty()
        {
            Entry::off(label)
        } else {
            Entry::on(label, Action::Page(page))
        }
    }

    pub(super) fn background(
        &self,
        list: &mut DrawList,
        canvas: Rect,
        screen: Screen,
        opacity: f32,
    ) {
        if screen == Screen::Pause {
            if !self.pause {
                list.rect(canvas, Color::BLACK.alpha(opacity));
                return;
            }
            // Deux moitiés symétriques comme dans PauseScreen01.nif.
            let half = canvas.width / 2.;
            for path in PAUSE {
                // Aux extrémités, rester dans le dernier texel pour que le
                // filtrage ne ramène pas le bord sombre au milieu de l'écran.
                let edge = 0.5 / if path == PAUSE[0] { 512. } else { 256. };
                for (x, u) in [(0., edge), (half, 1. - edge)] {
                    list.image_part(
                        Rect::new(x, 0., half, canvas.height),
                        path,
                        Color::WHITE.alpha(opacity),
                        [u, edge, 1. - u, 1. - edge],
                    );
                }
            }
        } else {
            list.rect(canvas, Color::BLACK);
            if self.posters.is_empty() {
                return;
            }
            let t = if self.interval > 0. {
                self.elapsed / self.interval
            } else {
                0.
            };
            let index = t as usize % self.posters.len();
            let crop = ((1. - 16. / 9. * canvas.height / canvas.width) / 2.).max(0.);
            let uv = [0., crop, 1., 1. - crop];
            list.image_part(canvas, &self.posters[index], Color::WHITE, uv);
            let remaining = (1. - t.fract()) * self.interval;
            let fade = (self.interval / 4.).min(0.8);
            if self.posters.len() > 1 && remaining < fade {
                let next = (index + 1) % self.posters.len();
                list.image_part(
                    canvas,
                    &self.posters[next],
                    Color::WHITE.alpha(1. - remaining / fade),
                    uv,
                );
            }
        }
    }

    pub(super) fn content(
        &self,
        list: &mut DrawList,
        canvas: Rect,
        tint: Color,
        esm: &EsmContents,
    ) {
        if matches!(self.page, Page::Root | Page::Leave) {
            return;
        }
        list.rect(canvas, Color::BLACK.alpha(0.91));
        let x = (canvas.width * 0.12).min(160.);
        let width = canvas.width - x - 440.;
        let font = FontId(7);
        let line = |y| Rect::new(x, y, width, 48.);
        let clip = Rect::new(x, 160., width, 600.);
        match self.page {
            Page::Credits => {
                let y = 200. - self.scroll;
                for c in self
                    .credits
                    .iter()
                    .skip_while(|c| c.y + y + c.h < 0.)
                    .take_while(|c| c.y + y < canvas.height)
                {
                    if c.w > 0. {
                        list.image(Rect::new(x, c.y + y, c.w, c.h), &c.text, c.color);
                    } else {
                        list.text(line(c.y + y), &c.text, font, c.color, Align::Left);
                    }
                }
            }
            Page::Downloads => {
                list.text(
                    line(88.),
                    esm.text("sDownloads", "Contenu téléchargeable"),
                    font,
                    tint,
                    Align::Left,
                );
                list.set_clip(Some(clip));
                for (i, label) in self.plugins.iter().enumerate() {
                    let y = clip.y + i as f32 * 48. - self.scroll;
                    if y + 48. > clip.y && y < clip.bottom() {
                        list.text(line(y), label, font, Color::WHITE, Align::Left);
                    }
                }
                list.set_clip(None);
                list.text(
                    line(804.),
                    "Extensions présentes dans Data",
                    FontId(2),
                    tint,
                    Align::Left,
                );
            }
            Page::Help => {
                list.text(
                    line(88.),
                    esm.text("sHelp", "Aide"),
                    font,
                    tint,
                    Align::Left,
                );
                for (i, (key, action)) in [
                    ("Échap", "Pause / Retour"),
                    ("Tab", "Pip-Boy"),
                    ("E", "Interagir"),
                    ("R", "Arme / Recharger"),
                    ("Clic gauche tenu", "Coup puissant"),
                    ("Clic droit", "Viser / Parer"),
                    ("F", "Changer de vue"),
                    ("Espace", "Sauter"),
                    ("Maj", "Courir"),
                    ("Ctrl", "S'accroupir"),
                    ("F5", "Sauvegarde rapide"),
                    ("F9", "Chargement rapide"),
                ]
                .iter()
                .enumerate()
                {
                    let row = line(184. + 64. * i as f32);
                    list.text(row, *key, font, tint, Align::Left);
                    list.text(row, *action, font, Color::WHITE, Align::Right);
                }
            }
            _ => {}
        }
    }
}

struct Credit {
    y: f32,
    w: f32,
    h: f32,
    color: Color,
    text: String,
}

// Le générique fourni est une colonne en police 7. Les balises Y ajustent
// l'interligne, les balises I réservent la hauteur de l'image.
fn credits(source: &str) -> Vec<Credit> {
    let mut lines = Vec::new();
    let mut color = Color::WHITE;
    let mut y = 0.;
    for line in source
        .lines()
        .map(str::trim)
        .filter(|s| !s.starts_with('*'))
    {
        let mut advance = 42.;
        for part in line.split('<') {
            let Some((tag, text)) = part.split_once('>') else {
                continue;
            };
            if let Some(value) = tag.strip_prefix("Y:") {
                advance += value.parse::<i32>().unwrap_or(0).clamp(-40, 960) as f32;
            } else if let Some(value) = tag.strip_prefix("C:") {
                let mut rgb = value.split(',').map(str::parse::<u8>);
                if let (Some(Ok(r)), Some(Ok(g)), Some(Ok(b))) =
                    (rgb.next(), rgb.next(), rgb.next())
                {
                    color = Color::rgb8(r, g, b);
                }
            } else if let Some(value) = tag.strip_prefix("I:") {
                let mut fields = value.split(',');
                if let (Some(w), Some(h), Some(a), Some(name)) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                    && name.to_ascii_lowercase().ends_with(".dds")
                    && !name.contains(['/', '\\', ':'])
                {
                    let w = w.parse::<u16>().unwrap_or(0).min(1024) as f32;
                    let h = h.parse::<u16>().unwrap_or(0).min(960) as f32;
                    let color = Color::WHITE.alpha(a.parse::<u8>().unwrap_or(255) as f32 / 255.);
                    lines.push(Credit {
                        y,
                        w,
                        h,
                        color,
                        text: format!(r"textures\interface\credits\{name}"),
                    });
                    advance = h;
                }
            }
            if !text.is_empty() {
                lines.push(Credit {
                    y,
                    w: 0.,
                    h: 48.,
                    color,
                    text: text.to_owned(),
                });
            }
        }
        y += advance;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_survive_a_mixed_case_file_name() -> std::io::Result<()> {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("fnv-credits-{}", std::process::id()));
        fs::create_dir(&dir)?;
        // Une archive 104 vide suffit au montage du dossier.
        let mut bsa = b"BSA\0".to_vec();
        bsa.extend([104u32, 36, 3, 0, 0, 0, 0, 0].map(u32::to_le_bytes).concat());
        fs::write(dir.join("Update.bsa"), bsa)?;
        fs::write(dir.join("Credits.TXT"), b"<C:255,182,066,255>\xc9quipe")?;
        let mut menu = Menu::new(Default::default());
        let vfs = VirtualFileSystem::mount(&dir).unwrap();
        menu.load_extras(&vfs, &Ini::default(), &EsmContents::default());
        drop(vfs);
        fs::remove_dir_all(dir)?;
        assert_eq!(menu.extras.credits.first().map(|line| line.text.as_str()), Some("Équipe"));
        Ok(())
    }

    #[test]
    fn credits_follow_the_ui_clock_and_keep_the_return_target() {
        let mut menu = Menu::new(Default::default());
        let esm = EsmContents::default();
        menu.extras.credits = credits(
            "* commentaire\n<I:0256,0064,255,Title.dds>\n<C:255,182,066,255>Équipe<Y:-15>\n<C:255,235,198,255>Nom",
        );
        assert_eq!(menu.extras.credits.len(), 3);
        assert_eq!(menu.extras.credits[1].text, "Équipe");
        assert_eq!(menu.extras.credits[1].color, Color::rgb8(255, 182, 66));
        assert_eq!(menu.extras.credits[2].y, 64. + 42. - 15.);
        menu.extras.speed = 40.;
        menu.open_page(Page::Credits);
        menu.advance(2.);
        assert_eq!(menu.extras.scroll, 80.);
        menu.move_selection(-1, &esm);
        assert_eq!(menu.extras.scroll, 32.);
        menu.advance(30.);
        assert_eq!(menu.activate(&esm), Action::Page(Page::Credits));
        assert!(!menu.back_page());
    }

    #[test]
    fn leaving_pause_defaults_to_return_and_keeps_both_exit_routes() {
        let mut menu = Menu::new(Default::default());
        let esm = EsmContents::default();
        menu.go_to(Screen::Pause);
        assert_eq!(menu.activate(&esm), Action::Resume);
        menu.move_selection(1, &esm);
        assert_eq!(menu.activate(&esm), Action::Page(Page::Help));
        menu.move_selection(1, &esm);
        assert_eq!(menu.activate(&esm), Action::Page(Page::Leave));
        menu.open_page(Page::Leave);
        assert_eq!(menu.activate(&esm), Action::Page(Page::Root));
        menu.move_selection(-1, &esm);
        assert_eq!(menu.activate(&esm), Action::Quit);
        menu.move_selection(-1, &esm);
        assert_eq!(menu.activate(&esm), Action::MainMenu);
        menu.go_to(Screen::Playing);
        assert_eq!(menu.activate(&esm), Action::None);
    }
}
