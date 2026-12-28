//! Les tuiles : le système d'interface du moteur d'origine, interprété depuis `menus\*.xml`.
//!
//! Chaque écran du jeu — le HUD, le menu de démarrage, l'écran de chargement, les pages du
//! Pip-Boy — est décrit par un fichier XML qui déclare un arbre de **tuiles** (`<rect>`,
//! `<image>`, `<text>`, `<hotrect>`...). Chaque tuile porte des **traits** : sa position, sa
//! taille, son image, son texte, sa transparence, et autant de traits libres (`_x_buffer`,
//! `user0`) que l'écran en a besoin.
//!
//! Un trait n'est pas forcément une constante. C'est le plus souvent une petite **expression**,
//! une suite d'opérateurs appliqués à un accumulateur :
//!
//! ```xml
//! <x>
//!     <copy src="parent()" trait="width"/>
//!     <sub src="me()" trait="width"/>
//!     <sub src="parent()" trait="_x_buffer"/>
//! </x>
//! ```
//!
//! — « la largeur du parent, moins la mienne, moins la marge » : le menu se colle au bord droit
//! quelle que soit la largeur de l'écran. Les opérandes peuvent eux-mêmes être des expressions
//! imbriquées. Les 120 fichiers du jeu en comptent 5 774 `<copy>`.
//!
//! Le partage du travail est celui du jeu : le XML dit **à quoi ressemble** un écran, le code dit
//! **ce qu'il contient**. Le code ne dessine rien ; il pose des valeurs dans des traits (le texte
//! d'une ligne, la longueur d'une jauge), crée des tuiles à partir des `<template>` que le XML
//! déclare (une ligne de liste par objet), et le XML fait le reste. C'est ce que font les modules
//! `game::hud` et `game::menu` ; celui-ci n'est que l'interpréteur.
//!
//! Quelques règles du langage, retrouvées dans les fichiers eux-mêmes :
//!
//! - `&true;` vaut 1 et `&false;` 0, comme un trait absent : voir [`TRUE`] ;
//! - un nom de trait qui finit par `_` est complété par la valeur courante de l'accumulateur :
//!   `brightness.xml` lit `_brightness_2` en écrivant `<copy src="me()" trait="_brightness_"/>`
//!   après avoir mis 2 dans l'accumulateur ;
//! - `<onlyif>` remet l'accumulateur à zéro si son opérande est faux : « ajoute 20, seulement sur
//!   console » s'écrit `<add><copy>20</copy><onlyif>&xbox;</onlyif></add>` ;
//! - le `x` d'un texte est son **point d'ancrage**, pas son bord gauche : un texte justifié à
//!   droite se termine en `x` (c'est ce que suppose `text_box.xml`, qui ajoute la demi-largeur de
//!   la boîte pour centrer un libellé) ;
//! - les positions sont relatives au plus proche ancêtre qui a `<locus>&true;</locus>`.

mod buttons;
mod eval;
mod load;
pub mod draw;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::formats::dds;
use crate::formats::fnt::{self, BitmapFont};
use crate::formats::ini::Ini;
use crate::formats::xml::{self, Element, Node};
use crate::vfs::VirtualFileSystem;

pub(super) use buttons::Button;
pub use draw::{Placement, SystemColors};

pub type TileId = usize;

/// Valeur de `&true;`.
///
/// 1, et `&false;` vaut 0 — et non 2 et 1 comme dans les menus d'Oblivion, dont ce format
/// descend. Deux fichiers de New Vegas le montrent sans ambiguïté :
/// - `map_menu.xml` choisit l'image d'une case par `_selected` suivi du nom `_Filename_`, et ne
///   déclare que `_Filename_0` (case vide) et `_Filename_1` (case pleine) ;
/// - `list_box.xml` affiche l'ascenseur si `_scrollbar_vis` vaut -1 (automatique) ou 1
///   (toujours), et le menu de démarrage le cache en y mettant `&false;`.
pub const TRUE: f32 = 1.0;
/// Valeur de `&false;`.
pub const FALSE: f32 = 0.0;

/// Les valeurs de `&left;`, `&center;` et `&right;` : des bits, que `<justify>` compare.
pub const LEFT: f32 = 1.0;
pub const CENTER: f32 = 2.0;
pub const RIGHT: f32 = 4.0;

/// La valeur d'un trait : un nombre ou un texte. Le langage ne connaît rien d'autre — les
/// booléens sont les nombres 1 et 0, les chemins d'image des textes.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Num(f32),
    Str(String),
}

impl Value {
    pub fn num(&self) -> f32 {
        match self {
            Value::Num(n) => *n,
            Value::Str(s) => s.trim().parse().unwrap_or(0.0),
        }
    }

    /// Vrai pour tout sauf 0 (trait absent), 1 (`&false;`) et le texte vide.
    pub fn truthy(&self) -> bool {
        match self {
            Value::Num(n) => *n != 0.0,
            Value::Str(s) => !s.trim().is_empty(),
        }
    }

    pub fn text(&self) -> String {
        match self {
            Value::Num(n) => format_number(*n),
            Value::Str(s) => s.clone(),
        }
    }
}

impl From<f32> for Value {
    fn from(n: f32) -> Self {
        Value::Num(n)
    }
}

impl From<i32> for Value {
    fn from(n: i32) -> Self {
        Value::Num(n as f32)
    }
}

impl From<usize> for Value {
    fn from(n: usize) -> Self {
        Value::Num(n as f32)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Num(if b { TRUE } else { FALSE })
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Str(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Str(s)
    }
}

/// Un nombre comme le jeu l'affiche : sans décimales quand il est entier — c'est le cas de
/// presque tout, et `_filename_` + 3 doit donner `_filename_3`, pas `_filename_3.0`.
pub fn format_number(n: f32) -> String {
    if n.fract() == 0.0 && n.abs() < 1e9 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Menu,
    Rect,
    /// Un rectangle que la souris peut désigner.
    HotRect,
    Image,
    Text,
    /// Un modèle 3D posé dans l'interface (l'écran de pause, le chronomètre d'apnée). Non dessiné.
    Nif,
    Radial,
}

impl Kind {
    fn from_tag(tag: &str) -> Option<Kind> {
        Some(match tag {
            "menu" => Kind::Menu,
            "rect" => Kind::Rect,
            "hotrect" => Kind::HotRect,
            "image" => Kind::Image,
            "text" => Kind::Text,
            "nif" => Kind::Nif,
            "radial" => Kind::Radial,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TraitId(u32);

/// Comment un trait obtient sa valeur.
#[derive(Debug, Clone)]
enum Expr {
    Const(Value),
    Ops(Arc<[Op]>),
}

#[derive(Debug, Clone)]
struct Op {
    kind: OpKind,
    operand: Operand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpKind {
    Copy,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Min,
    Max,
    Floor,
    Ceil,
    Round,
    Abs,
    Rand,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    And,
    Or,
    Not,
    OnlyIf,
    OnlyIfNot,
}

#[derive(Debug, Clone)]
enum Operand {
    Absent,
    Const(Value),
    Ref { src: Src, name: TraitName },
    Nested(Arc<[Op]>),
}

/// Le trait désigné par un `trait="..."`.
#[derive(Debug, Clone)]
struct TraitName {
    /// Le nom en minuscules.
    text: String,
    /// Son identifiant s'il n'est pas dynamique.
    id: TraitId,
    /// Le nom finit par `_` : il se complète de la valeur de l'accumulateur.
    dynamic: bool,
}

/// La tuile désignée par un `src="..."`.
#[derive(Debug, Clone, PartialEq)]
enum Src {
    Me,
    Parent,
    Grandparent,
    Sibling(String),
    Child(String),
    /// L'écran : sa taille et ses marges de sécurité.
    Screen,
    /// La racine du menu, par laquelle le code et le XML se parlent (`user0`, `_item_height`).
    Io,
    /// Les constantes partagées de `globals.xml`.
    Globals,
    /// Une tuile ou un menu, par son nom.
    Named(String),
}

pub struct Tile {
    pub kind: Kind,
    /// Le nom, en minuscules. Vide pour une tuile anonyme.
    pub name: String,
    pub parent: Option<TileId>,
    pub children: Vec<TileId>,
    /// La racine du menu auquel la tuile appartient.
    pub menu: TileId,
    traits: Vec<(TraitId, Expr)>,
    alive: bool,
    button: Option<Button>,
}

/// Les identifiants des traits que l'interpréteur lui-même consulte.
#[derive(Clone, Copy)]
pub(crate) struct Known {
    pub x: TraitId,
    pub y: TraitId,
    pub width: TraitId,
    pub height: TraitId,
    pub visible: TraitId,
    pub alpha: TraitId,
    pub brightness: TraitId,
    pub depth: TraitId,
    pub locus: TraitId,
    pub filename: TraitId,
    pub string: TraitId,
    pub pc_button: TraitId,
    pub font: TraitId,
    pub justify: TraitId,
    pub wrapwidth: TraitId,
    pub wraplines: TraitId,
    pub zoom: TraitId,
    pub rotateangle: TraitId,
    pub tile: TraitId,
    pub systemcolor: TraitId,
    pub red: TraitId,
    pub green: TraitId,
    pub blue: TraitId,
    pub clips: TraitId,
    pub clipwindow: TraitId,
    pub target: TraitId,
    pub cropx: TraitId,
    pub cropy: TraitId,
    pub cropoffsetx: TraitId,
    pub cropoffsety: TraitId,
    pub filewidth: TraitId,
    pub fileheight: TraitId,
    pub childcount: TraitId,
}

/// Les dimensions et marges de l'écran, telles que `screen()` les expose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenInfo {
    pub width: f32,
    pub height: f32,
    /// Marges de sécurité (`iSafeZoneX` / `iSafeZoneY`), en unités d'interface.
    pub crop: [f32; 2],
}

impl Default for ScreenInfo {
    fn default() -> Self {
        Self { width: 1280.0, height: 960.0, crop: [15.0, 15.0] }
    }
}

/// Tout ce que l'interpréteur va chercher hors de l'arbre : les fichiers, les libellés, les
/// polices et la taille des images.
#[derive(Default)]
pub struct Library {
    /// Les fichiers XML déjà lus, par nom de fichier en minuscules (sans dossier) et par chemin
    /// complet : les `<include>` ne donnent que le nom.
    files: HashMap<String, Arc<Vec<Node>>>,
    /// Les `GMST` de type chaîne, clés en minuscules : `&-sStatsXP;` vaut le texte de `sStatsXP`.
    strings: HashMap<String, String>,
    fonts: HashMap<usize, BitmapFont>,
    /// Opacité du fond noir des menus, `fMenuBackgroundOpacity` de `[Interface]` (0,76 dans
    /// `Fallout_default.ini`). Voir [`Tiles::new`].
    menu_background: Option<f32>,
    /// Les images d'interface par nom de fichier : `<filename> solid.dds </filename>` ne dit pas
    /// dans quel dossier chercher.
    images: HashMap<String, String>,
    sizes: RefCell<HashMap<String, Option<[f32; 2]>>>,
    vfs: Option<Arc<VirtualFileSystem>>,
}

impl Library {
    /// Indexe les écrans, les polices et les images d'interface du jeu.
    pub fn load(vfs: Arc<VirtualFileSystem>, settings: &Ini, strings: HashMap<String, String>) -> Self {
        let mut library = Library {
            strings,
            vfs: Some(vfs.clone()),
            menu_background: settings.get("Interface", "fMenuBackgroundOpacity").and_then(|v| v.parse().ok()),
            ..Library::default()
        };

        for path in vfs.find("menus\\") {
            if !path.ends_with(".xml") {
                continue;
            }
            let Ok(bytes) = vfs.read(&path) else { continue };
            library.add_file(&path, &bytes);
        }

        for (index, path) in fnt::files(settings, |p| vfs.exists(p)) {
            // Sans atlas, le dessin se rabat sur une autre police. La mesurer aussi ici.
            if let Some(font) = vfs.read(path).ok().and_then(|b| fnt::parse(&b))
                && (vfs.exists(&font.atlas_path())
                    || vfs.read(&font.raw_atlas_path()).ok().and_then(fnt::RawAtlas::parse).is_some())
            {
                library.fonts.insert(index, font);
            }
        }

        // Les noms nus (`solid.dds`) se cherchent dans le dossier de l'interface. À nom égal, le
        // chemin le plus court gagne : `shared\solid.dds` (4 x 4, celui des traits) plutôt que
        // `shared\background\solid.dds` (1024 x 256, celui des fonds).
        for path in vfs.find("textures\\interface\\") {
            if !path.ends_with(".dds") {
                continue;
            }
            let base = path.rsplit('\\').next().unwrap_or(&path).to_string();
            match library.images.get(&base) {
                Some(existing) if existing.len() <= path.len() => {}
                _ => {
                    library.images.insert(base, path);
                }
            }
        }

        println!(
            "[Interface] {} écran(s) XML, {} police(s), {} image(s) d'interface indexés.",
            library.files.len() / 2,
            library.fonts.len(),
            library.images.len()
        );
        library
    }

    /// Ajoute un fichier XML. Sert au chargement, et aux tests qui n'ont pas d'archives.
    pub fn add_file(&mut self, path: &str, bytes: &[u8]) {
        let nodes = Arc::new(xml::parse_bytes(bytes));
        let path = path.to_lowercase().replace('/', "\\");
        let base = path.rsplit('\\').next().unwrap_or(&path).to_string();
        self.files.insert(base, nodes.clone());
        self.files.insert(path, nodes);
    }

    #[cfg(test)]
    pub fn add_string(&mut self, name: &str, text: &str) {
        self.strings.insert(name.to_lowercase(), text.to_string());
    }

    /// Déclare la taille d'une image sans la lire : pour les tests.
    #[cfg(test)]
    pub fn add_image_size(&mut self, path: &str, size: [f32; 2]) {
        self.sizes.borrow_mut().insert(self.image_path(path), Some(size));
    }

    fn file(&self, name: &str) -> Option<Arc<Vec<Node>>> {
        let key = name.trim().to_lowercase().replace('/', "\\");
        self.files.get(&key).cloned().or_else(|| {
            let base = key.rsplit('\\').next().unwrap_or(&key);
            self.files.get(base).cloned()
        })
    }

    fn string(&self, name: &str) -> Option<&str> {
        self.strings.get(&name.to_lowercase()).map(String::as_str)
    }

    pub fn font(&self, index: usize) -> Option<&BitmapFont> {
        fnt::select(&self.fonts, index)
    }

    /// Chemin VFS d'une image désignée comme le fait le XML.
    pub fn image_path(&self, filename: &str) -> String {
        let name = filename.trim().to_lowercase().replace('/', "\\");
        if name.is_empty() {
            return name;
        }
        if !name.contains('\\') {
            if let Some(path) = self.images.get(&name) {
                return path.clone();
            }
            return format!("textures\\interface\\{name}");
        }
        let path = if name.starts_with("textures\\") { name } else { format!("textures\\{name}") };
        // `lockpick_menu.xml` nomme `Interface\Shared\Line\solid.dds`, qui n'existe pas : le jeu
        // trouve l'image dans son atlas, sous son seul nom, comme quand le fichier l'écrit ainsi.
        let missing = self.vfs.as_ref().is_some_and(|vfs| !vfs.exists(&path));
        match path.rsplit('\\').next().and_then(|short| self.images.get(short)) {
            Some(known) if missing => known.clone(),
            _ => path,
        }
    }

    /// Taille d'une image en pixels, lue dans l'en-tête de son DDS et gardée.
    pub fn image_size(&self, filename: &str) -> Option<[f32; 2]> {
        let path = self.image_path(filename);
        if path.is_empty() {
            return None;
        }
        if let Some(known) = self.sizes.borrow().get(&path) {
            return *known;
        }
        let size = self
            .vfs
            .as_ref()
            .and_then(|vfs| vfs.read(&path).ok())
            .and_then(dds::parse)
            .map(|image| [image.width as f32, image.height as f32]);
        self.sizes.borrow_mut().insert(path, size);
        size
    }
}

/// L'arbre de tous les écrans chargés.
pub struct Tiles {
    buttons: buttons::Buttons,
    tiles: Vec<Tile>,
    free: Vec<TileId>,
    names: HashMap<String, TraitId>,
    pub(crate) known: Known,
    /// Les menus chargés, par nom en minuscules.
    menus: HashMap<String, TileId>,
    globals: Option<TileId>,
    /// Les `<template>` de chaque menu, par nom : le code les instancie à la demande.
    templates: HashMap<(TileId, String), Arc<Element>>,
    pub library: Library,
    screen: ScreenInfo,
    cache: RefCell<HashMap<(TileId, TraitId), Value>>,
    busy: RefCell<HashSet<(TileId, TraitId)>>,
    /// Les tuiles désignées par leur nom (`src="lb_scrollbar"`), retrouvées une fois par menu.
    named: RefCell<HashMap<(TileId, String), Option<TileId>>>,
    /// Les entités inconnues déjà signalées.
    warned: RefCell<HashSet<String>>,
}

impl Tiles {
    pub fn new(library: Library) -> Self {
        let mut names = HashMap::new();
        let mut intern = |name: &str| {
            let next = TraitId(names.len() as u32);
            *names.entry(name.to_string()).or_insert(next)
        };
        let known = Known {
            x: intern("x"),
            y: intern("y"),
            width: intern("width"),
            height: intern("height"),
            visible: intern("visible"),
            alpha: intern("alpha"),
            brightness: intern("brightness"),
            depth: intern("depth"),
            locus: intern("locus"),
            filename: intern("filename"),
            string: intern("string"),
            pc_button: intern("_pcbuttontext"),
            font: intern("font"),
            justify: intern("justify"),
            wrapwidth: intern("wrapwidth"),
            wraplines: intern("wraplines"),
            zoom: intern("zoom"),
            rotateangle: intern("rotateangle"),
            tile: intern("tile"),
            systemcolor: intern("systemcolor"),
            red: intern("red"),
            green: intern("green"),
            blue: intern("blue"),
            clips: intern("clips"),
            clipwindow: intern("clipwindow"),
            target: intern("target"),
            cropx: intern("cropx"),
            cropy: intern("cropy"),
            cropoffsetx: intern("cropoffsetx"),
            cropoffsety: intern("cropoffsety"),
            filewidth: intern("filewidth"),
            fileheight: intern("fileheight"),
            childcount: intern("childcount"),
        };
        let mut tiles = Self {
            buttons: Default::default(),
            tiles: Vec::new(),
            free: Vec::new(),
            names,
            known,
            menus: HashMap::new(),
            globals: None,
            templates: HashMap::new(),
            library,
            screen: ScreenInfo::default(),
            cache: RefCell::new(HashMap::new()),
            busy: RefCell::new(HashSet::new()),
            named: RefCell::new(HashMap::new()),
            warned: RefCell::new(HashSet::new()),
        };
        tiles.load_globals();
        // Le fond noir que les menus posent sur le monde (`CGM_Background` du `CharGenMenu`,
        // les boîtes de boutons) prend son opacité dans `globals()._background_fill_alpha`, que
        // `globals.xml` ne déclare pas : l'exécutable l'y écrit d'après `fMenuBackgroundOpacity`,
        // en 0 à 255. Sans lui, le fond est transparent et le menu flotte sur le décor.
        let opacity = tiles.library.menu_background.unwrap_or(0.76).clamp(0.0, 1.0);
        if let Some(globals) = tiles.globals {
            tiles.set(globals, "_background_fill_alpha", opacity * 255.0);
        }
        tiles
    }

    // --- Noms de traits ---------------------------------------------------------------------

    fn intern(&mut self, name: &str) -> TraitId {
        let name = name.trim().to_lowercase();
        let next = TraitId(self.names.len() as u32);
        *self.names.entry(name).or_insert(next)
    }

    fn lookup(&self, name: &str) -> Option<TraitId> {
        self.names.get(&name.trim().to_lowercase()).copied()
    }

    // --- Arbre ------------------------------------------------------------------------------

    fn alloc(&mut self, kind: Kind, name: &str, parent: Option<TileId>, menu: Option<TileId>) -> TileId {
        let tile = Tile {
            kind,
            name: name.trim().to_lowercase(),
            parent,
            children: Vec::new(),
            menu: 0,
            traits: Vec::new(),
            alive: true,
            button: None,
        };
        let id = match self.free.pop() {
            Some(id) => {
                self.tiles[id] = tile;
                id
            }
            None => {
                self.tiles.push(tile);
                self.tiles.len() - 1
            }
        };
        self.tiles[id].menu = menu.unwrap_or(id);
        if let Some(parent) = parent {
            self.tiles[parent].children.push(id);
        }
        self.restructure();
        id
    }

    /// Le menu chargé sous ce nom (celui de son attribut `name`).
    #[cfg(test)]
    pub fn menu(&self, name: &str) -> Option<TileId> {
        self.menus.get(&name.to_lowercase()).copied()
    }

    /// La première tuile de ce nom sous `root`, en profondeur d'abord.
    pub fn find(&self, root: TileId, name: &str) -> Option<TileId> {
        let name = name.to_lowercase();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let tile = &self.tiles[id];
            if id != root && tile.name == name {
                return Some(id);
            }
            stack.extend(tile.children.iter().rev());
        }
        None
    }

    /// La fille directe de ce nom.
    #[cfg(test)]
    pub fn child(&self, parent: TileId, name: &str) -> Option<TileId> {
        let name = name.to_lowercase();
        self.tiles[parent].children.iter().copied().find(|&c| self.tiles[c].name == name)
    }

    pub fn children(&self, parent: TileId) -> &[TileId] {
        &self.tiles[parent].children
    }

    /// Détache une tuile et toute sa descendance, et rend leurs places.
    pub fn remove(&mut self, id: TileId) {
        if !self.tiles[id].alive {
            return;
        }
        if let Some(parent) = self.tiles[id].parent {
            self.tiles[parent].children.retain(|&c| c != id);
        }
        let mut stack = vec![id];
        while let Some(t) = stack.pop() {
            let tile = &mut self.tiles[t];
            tile.alive = false;
            tile.parent = None;
            stack.extend(std::mem::take(&mut tile.children));
            tile.traits.clear();
            self.free.push(t);
        }
        self.restructure();
    }

    /// Crée, sous `parent`, la tuile que décrit le `<template>` `template` de son menu.
    pub fn instantiate(&mut self, parent: TileId, template: &str) -> Option<TileId> {
        let menu = self.tiles[parent].menu;
        let element = self.templates.get(&(menu, template.to_lowercase())).cloned()?;
        // Le modèle enveloppe une seule tuile : c'est elle qu'on crée.
        let inner = element.elements().find(|e| Kind::from_tag(&e.name).is_some())?;
        Some(self.build(inner, Some(parent), Some(menu), 0))
    }

    // --- Traits -----------------------------------------------------------------------------

    /// Pose une valeur, comme le fait le code du jeu. Elle remplace l'expression du XML s'il y en
    /// avait une.
    pub fn set(&mut self, tile: TileId, name: &str, value: impl Into<Value>) {
        let value = value.into();
        let id = self.intern(name);
        self.set_id(tile, id, value);
    }

    /// Afficher la touche traduite pour un dessin et rendre au menu son expression XML.
    pub(super) fn with_key<R>(&mut self, tile: TileId, name: &str, key: &str, fallback: &str, draw: impl FnOnce(&mut Self) -> R) -> R {
        let Some(id) = self.lookup(name) else { return draw(self) };
        let Some((_, expr)) = self.tiles[tile].traits.iter_mut().find(|(t, _)| *t == id) else { return draw(self) };
        let text = self.library.string(key).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback);
        let original = std::mem::replace(expr, Expr::Const(format!("({text})").into()));
        self.invalidate();
        let result = draw(self);
        self.define(tile, id, original);
        self.invalidate();
        result
    }

    fn set_id(&mut self, tile: TileId, id: TraitId, value: Value) {
        let traits = &mut self.tiles[tile].traits;
        match traits.iter_mut().find(|(t, _)| *t == id) {
            Some((_, Expr::Const(existing))) if *existing == value => return,
            Some((_, expr)) => *expr = Expr::Const(value),
            None => traits.push((id, Expr::Const(value))),
        }
        self.invalidate();
    }

    fn define(&mut self, tile: TileId, id: TraitId, expr: Expr) {
        let traits = &mut self.tiles[tile].traits;
        match traits.iter_mut().find(|(t, _)| *t == id) {
            Some((_, existing)) => *existing = expr,
            None => traits.push((id, expr)),
        }
    }

    fn defines_id(&self, tile: TileId, id: TraitId) -> bool {
        self.tiles[tile].traits.iter().any(|(t, _)| *t == id)
    }

    /// La valeur d'un trait.
    pub fn get(&self, tile: TileId, name: &str) -> Value {
        match self.lookup(name) {
            Some(id) => self.value(tile, id),
            None => Value::Num(0.0),
        }
    }

    pub fn num(&self, tile: TileId, name: &str) -> f32 {
        self.get(tile, name).num()
    }

    pub fn set_screen(&mut self, screen: ScreenInfo) {
        if self.screen != screen {
            self.screen = screen;
            self.invalidate();
        }
    }

    pub fn screen(&self) -> ScreenInfo {
        self.screen
    }

    fn invalidate(&self) {
        self.cache.borrow_mut().clear();
    }

    /// Une tuile est née ou morte : les recherches par nom sont à refaire aussi.
    fn restructure(&self) {
        self.invalidate();
        self.named.borrow_mut().clear();
    }
}

#[cfg(test)]
mod tests;
