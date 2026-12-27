//! De l'arbre de tuiles à la liste de dessin.
//!
//! Quelques règles du moteur d'origine, déduites de ce que les fichiers supposent :
//!
//! - une tuile invisible cache toute sa descendance ;
//! - la transparence (`alpha`) et la luminosité (`brightness`) ne s'héritent **pas** : la boîte
//!   de `box.xml` a une transparence de remplissage nulle, et ses quatre traits doivent pourtant
//!   rester visibles. Seul l'écran entier peut être fondu, par [`Placement::alpha`] ;
//! - la teinte (`systemcolor`) s'hérite : `hud_main_menu.xml` la pose une fois sur sa branche, et
//!   tous les textes dessous la prennent ;
//! - `depth` s'additionne de parent en enfant, et décide de ce qui recouvre quoi ;
//! - une tuile qui a `<clips>&true;</clips>` est rognée au cadre du plus proche ancêtre qui a
//!   `<clipwindow>&true;</clipwindow>` — c'est ainsi qu'une liste cache les lignes qui ont défilé
//!   hors de vue.
//!
//! Pour les images, `<zoom>` absent ou négatif (`&scale;`) étire l'image dans la tuile ; un zoom
//! positif la montre à sa taille propre multipliée par le zoom, la tuile servant de fenêtre. C'est
//! ce qui fait de la bande de 1 024 pixels de `glow_hud_comp_direction_strip.dds`, vue dans une
//! tuile de 345, une boussole et pas un bandeau écrasé. `<tile>&true;</tile>` répète l'image au
//! lieu de l'étirer : les graduations des jauges.

use crate::formats::ini::Ini;
use crate::render::ui::{Align, Color, Command, DrawList, FontId, Rect};

use super::*;

/// Valeurs de `<systemcolor>`.
pub const NO_COLOR: f32 = 0.0;
pub const HUD_MAIN: f32 = 1.0;
pub const HUD_ALT: f32 = 2.0;
pub const TERMINAL: f32 = 3.0;
pub const PIPBOY: f32 = 4.0;
pub const MAIN_MENU: f32 = 5.0;
pub const SYSTEM: f32 = 6.0;
/// La tuile donne sa propre couleur, par ses traits `red`, `green` et `blue`.
pub const LOCAL_COLOR: f32 = 7.0;

/// Les teintes de l'interface, lues dans la section `[Interface]` de la configuration
/// (`iSystemColorHUDMainRed`...). Le joueur les règle dans les options du jeu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SystemColors {
    pub hud_main: Color,
    pub hud_alt: Color,
    pub terminal: Color,
    pub pipboy: Color,
    pub main_menu: Color,
    pub system: Color,
}

impl SystemColors {
    pub fn from_settings(settings: &Ini) -> Self {
        let color = |name: &str, fallback: (u8, u8, u8)| {
            let channel = |suffix: &str, default: u8| {
                settings.float("Interface", &format!("iSystemColor{name}{suffix}"), default as f32).clamp(0.0, 255.0)
                    as u8
            };
            Color::rgb8(channel("Red", fallback.0), channel("Green", fallback.1), channel("Blue", fallback.2))
        };
        // Les deux préférences sont des entiers RVBA, parfois trop grands
        // pour un i32. Le passage par un flottant perdrait des bits.
        let packed = |key| {
            let raw = settings.get("Interface", key)?.parse::<u32>().ok()?;
            let [r, g, b, _] = raw.to_be_bytes();
            Some(Color::rgb8(r, g, b))
        };
        Self {
            hud_main: packed("uHUDColor").unwrap_or_else(|| color("HUDMain", (26, 255, 128))),
            hud_alt: color("HUDAlt", (255, 67, 42)),
            terminal: color("Terminal", (33, 231, 121)),
            pipboy: packed("uPipboyColor").unwrap_or_else(|| color("Pipboy", (26, 255, 128))),
            main_menu: packed("uHUDColor").unwrap_or_else(|| color("MainMenu", (199, 255, 165))),
            system: color("System", (26, 255, 128)),
        }
    }

    fn get(&self, code: f32) -> Option<Color> {
        Some(match code.round() as i32 {
            1 => self.hud_main,
            2 => self.hud_alt,
            3 => self.terminal,
            4 => self.pipboy,
            5 => self.main_menu,
            6 => self.system,
            _ => return None,
        })
    }
}

impl Default for SystemColors {
    fn default() -> Self {
        Self::from_settings(&Ini::default())
    }
}

/// Où poser un écran dans le cadre de dessin : `écran = origin + xml × scale`, et son fondu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub origin: [f32; 2],
    pub scale: f32,
    pub alpha: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Self { origin: [0.0, 0.0], scale: 1.0, alpha: 1.0 }
    }
}

impl Placement {
    fn rect(&self, rect: Rect) -> Rect {
        Rect::new(
            self.origin[0] + rect.x * self.scale,
            self.origin[1] + rect.y * self.scale,
            rect.width * self.scale,
            rect.height * self.scale,
        )
    }
}

/// Une tuile que la souris peut désigner, et son cadre à l'écran.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HotSpot {
    pub tile: TileId,
    pub rect: Rect,
    clip: Option<Rect>,
    depth: f32,
}

impl HotSpot {
    /// La part cliquable après découpage, dans le même repère que le dessin.
    /// Garder le cadre entier pour le placement des lettres et des jauges.
    pub(crate) fn visible_rect(&self) -> Option<Rect> {
        let Some(clip) = self.clip else { return Some(self.rect) };
        let left = self.rect.x.max(clip.x);
        let top = self.rect.y.max(clip.y);
        let right = self.rect.right().min(clip.right());
        let bottom = self.rect.bottom().min(clip.bottom());
        (right > left && bottom > top).then(|| Rect::new(left, top, right - left, bottom - top))
    }
}

/// Ce que l'on sait d'une tuile en descendant l'arbre.
#[derive(Clone, Copy)]
struct Context {
    /// Origine des positions : celle du plus proche ancêtre `locus`.
    origin: [f32; 2],
    depth: f32,
    /// Teinte héritée, `None` si aucun ancêtre n'en pose.
    color: Option<f32>,
    /// Cadre du plus proche ancêtre `clipwindow`.
    window: Option<Rect>,
    /// Cadre auquel la tuile courante est rognée.
    clip: Option<Rect>,
}

struct Item {
    depth: f32,
    order: usize,
    clip: Option<Rect>,
    command: Command,
}

impl Tiles {
    /// Dessine le menu `root` et rend les zones que la souris peut désigner, la plus haute
    /// d'abord.
    pub fn draw(
        &self,
        root: TileId,
        list: &mut DrawList,
        colors: &SystemColors,
        placement: Placement,
    ) -> Vec<HotSpot> {
        let mut items = Vec::new();
        let mut hot = Vec::new();
        let context = Context { origin: [0.0, 0.0], depth: 0.0, color: None, window: None, clip: None };
        self.visit(root, context, colors, &placement, &mut items, &mut hot);

        items.sort_by(|a, b| a.depth.total_cmp(&b.depth).then(a.order.cmp(&b.order)));
        for item in items {
            list.set_clip(item.clip.map(|c| placement.rect(c)));
            list.push(item.command);
        }
        list.set_clip(None);

        hot.sort_by(|a, b| b.depth.total_cmp(&a.depth));
        hot
    }

    fn visit(
        &self,
        id: TileId,
        context: Context,
        colors: &SystemColors,
        placement: &Placement,
        items: &mut Vec<Item>,
        hot: &mut Vec<HotSpot>,
    ) {
        let k = self.known;
        let tile = &self.tiles[id];
        if !self.value(id, k.visible).truthy() {
            return;
        }

        let x = self.value(id, k.x).num();
        let y = self.value(id, k.y).num();
        let width = self.value(id, k.width).num();
        let height = self.value(id, k.height).num();
        let depth = context.depth + self.value(id, k.depth).num();
        let color = if self.defines_id(id, k.systemcolor) {
            Some(self.value(id, k.systemcolor).num())
        } else {
            context.color
        };
        let clip = if self.value(id, k.clips).truthy() { context.window } else { context.clip };
        let position = [context.origin[0] + x, context.origin[1] + y];
        let order = items.len();

        match tile.kind {
            // Une part de la roue des compagnons : une image comme une autre, que l'on désigne par sa direction.
            Kind::Image | Kind::Radial => {
                if let Some(command) = self.image_command(id, position, [width, height], color, colors, placement) {
                    items.push(Item { depth, order, clip, command });
                }
            }
            Kind::Text => {
                if let Some(command) = self.text_command(id, position, [width, height], color, colors, placement) {
                    items.push(Item { depth, order, clip, command });
                }
            }
            Kind::HotRect => {
                // Une zone cliquable peut porter sa propre image : le fond qui s'allume sous une
                // ligne du Reflectron (`RSM_list_item`, `solid.dds`), le curseur du piratage.
                if !self.value(id, k.filename).text().trim().is_empty()
                    && let Some(command) = self.image_command(id, position, [width, height], color, colors, placement)
                {
                    items.push(Item { depth, order, clip, command });
                }
            }
            _ => {}
        }

        let locus = tile.kind == Kind::Menu || self.value(id, k.locus).truthy();
        let frame = Rect::new(position[0], position[1], width, height);
        // Les flèches des jauges de StartMenu sont des images ciblables.
        if matches!(tile.kind, Kind::HotRect | Kind::Image) && self.value(id, k.target).truthy() {
            hot.push(HotSpot { tile: id, rect: placement.rect(frame), clip: clip.map(|c| placement.rect(c)), depth });
        }
        let child = Context {
            origin: if locus { position } else { context.origin },
            depth,
            color,
            window: if self.value(id, k.clipwindow).truthy() { Some(frame) } else { context.window },
            clip,
        };
        for &c in &tile.children {
            self.visit(c, child, colors, placement, items, hot);
        }
    }

    /// La couleur d'une tuile : sa teinte, assombrie par sa luminosité, et sa transparence.
    fn tint(&self, id: TileId, code: Option<f32>, colors: &SystemColors, placement: &Placement) -> Color {
        let k = self.known;
        let base = match code {
            Some(c) if c == LOCAL_COLOR => {
                let channel = |t: TraitId| (self.value(id, t).num().clamp(0.0, 255.0)) as u8;
                Color::rgb8(channel(k.red), channel(k.green), channel(k.blue))
            }
            Some(c) => colors.get(c).unwrap_or(Color::WHITE),
            None => Color::WHITE,
        };
        let brightness = (self.value(id, k.brightness).num() / 255.0).clamp(0.0, 1.0);
        let alpha = (self.value(id, k.alpha).num() / 255.0).clamp(0.0, 1.0) * placement.alpha;
        base.dim(brightness).alpha(alpha)
    }

    fn image_command(
        &self,
        id: TileId,
        position: [f32; 2],
        size: [f32; 2],
        color: Option<f32>,
        colors: &SystemColors,
        placement: &Placement,
    ) -> Option<Command> {
        let k = self.known;
        // Un nom d'image calculé peut tomber à zéro — la tuile n'a alors rien à montrer : c'est
        // ainsi que les fichiers éteignent une image (`<filename>` fait d'un `onlyif`).
        let filename = match self.value(id, k.filename) {
            Value::Num(_) => return None,
            Value::Str(name) => name,
        };
        let path = self.library.image_path(&filename);
        if path.is_empty() {
            return None;
        }
        let zoom = self.defines_id(id, k.zoom).then(|| self.value(id, k.zoom).num());
        let tiled = self.value(id, k.tile).truthy();
        let crop = [self.value(id, k.cropoffsetx).num(), self.value(id, k.cropoffsety).num()];
        let file = self.library.image_size(&filename);
        // `cropx` rogne après l'agrandissement, dans l'unité de l'écran : les icônes de la carte, dessinées
        // au milieu d'une image de 64, perdent ainsi leur marge à toutes les tailles.
        let trimmed = [k.cropx, k.cropy].map(|axis| self.defines_id(id, axis).then(|| self.value(id, axis).num()));
        let (rect, uv) = match (trimmed, file, zoom) {
            ([x, y], Some(file), Some(zoom)) if zoom > 0.0 && (x.is_some() || y.is_some()) => {
                window(position, size, file, zoom / 100.0, [x.unwrap_or(0.0), y.unwrap_or(0.0)])
            }
            _ => image_geometry(position, size, file, zoom, tiled, crop)?,
        };
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        Some(Command::Image {
            rect: placement.rect(rect),
            path,
            color: self.tint(id, color, colors, placement),
            uv,
            angle: self.value(id, k.rotateangle).num(),
        })
    }

    fn text_command(
        &self,
        id: TileId,
        position: [f32; 2],
        size: [f32; 2],
        color: Option<f32>,
        colors: &SystemColors,
        placement: &Placement,
    ) -> Option<Command> {
        let k = self.known;
        let index = self.font_index(id);
        let font = self.library.font(index)?;
        let lines = self.text_lines(id, font);
        if lines.iter().all(|l| l.trim().is_empty()) {
            return None;
        }
        // Le `x` d'un texte est son point d'ancrage.
        let justify = self.value(id, k.justify).num();
        let (left, align) = if justify == RIGHT {
            (position[0] - size[0], Align::Right)
        } else if justify == CENTER {
            (position[0] - size[0] * 0.5, Align::Center)
        } else {
            (position[0], Align::Left)
        };
        // Une marge d'un pixel : le moteur de rendu recoupe les lignes à cette largeur, et une
        // ligne mesurée au pixel près ne doit pas y perdre son dernier mot.
        let rect = placement.rect(Rect::new(left, position[1], size[0] + 1.0, size[1]));
        Some(Command::Text {
            rect,
            text: lines.join("\n"),
            font: FontId(index),
            color: self.tint(id, color, colors, placement),
            align,
            wrap: lines.len() > 1,
            scale: placement.scale,
        })
    }
}

/// Une image vue par une fenêtre de la taille de la tuile, `crop` unités d'écran après son coin.
fn window(position: [f32; 2], size: [f32; 2], file: [f32; 2], factor: f32, crop: [f32; 2]) -> (Rect, [f32; 4]) {
    let whole = file.map(|side| (side * factor).max(1e-3));
    let shown: [f32; 2] = std::array::from_fn(|i| size[i].min(whole[i] - crop[i]).max(0.0));
    let uv = [
        crop[0] / whole[0], crop[1] / whole[1], (crop[0] + shown[0]) / whole[0], (crop[1] + shown[1]) / whole[1],
    ];
    (Rect::new(position[0], position[1], shown[0], shown[1]), uv)
}

/// Le rectangle à l'écran et la portion de texture d'une image.
fn image_geometry(
    position: [f32; 2],
    size: [f32; 2],
    file: Option<[f32; 2]>,
    zoom: Option<f32>,
    tiled: bool,
    crop: [f32; 2],
) -> Option<(Rect, [f32; 4])> {
    let stretched = (Rect::new(position[0], position[1], size[0], size[1]), [0.0, 0.0, 1.0, 1.0]);
    let Some(file) = file.filter(|f| f[0] > 0.0 && f[1] > 0.0) else {
        return Some(stretched);
    };
    let factor = match zoom {
        Some(z) if z > 0.0 => z / 100.0,
        _ => 1.0,
    };

    if tiled {
        let texels = [size[0] / factor, size[1] / factor];
        let uv = [
            crop[0] / file[0],
            crop[1] / file[1],
            (crop[0] + texels[0]) / file[0],
            (crop[1] + texels[1]) / file[1],
        ];
        return Some((Rect::new(position[0], position[1], size[0], size[1]), uv));
    }

    match zoom {
        Some(z) if z > 0.0 => {
            // La tuile est une fenêtre sur l'image à sa taille propre ; ce qui dépasse de
            // l'image n'est pas dessiné.
            let shown = [
                size[0].min(file[0] - crop[0]).max(0.0),
                size[1].min(file[1] - crop[1]).max(0.0),
            ];
            let uv = [
                crop[0] / file[0],
                crop[1] / file[1],
                (crop[0] + shown[0]) / file[0],
                (crop[1] + shown[1]) / file[1],
            ];
            Some((Rect::new(position[0], position[1], shown[0] * factor, shown[1] * factor), uv))
        }
        _ => Some(stretched),
    }
}
