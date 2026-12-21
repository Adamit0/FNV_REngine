//! Le Reflectron : le visage que le joueur se choisit chez Doc Mitchell.
//!
//! `ShowRaceMenu` ouvre `menus\chargen\race_sex_menu.xml`, le `RaceSexMenu`. À droite, un
//! panneau de Pip-Boy (`RSM_Background`) porte une liste, que le code remplit avec le gabarit
//! `RSM_list_item_template`, et deux boutons, « Retour » et « OK » ; le reste de l'écran est la
//! tête du joueur, que le moteur dessine en 3D (voir `render::bust`).
//!
//! La liste ne s'empile pas toute seule : chaque ligne porte un numéro de liste (`user0`), et
//! n'est visible que si le menu montre cette liste-là (`user0` du menu) et qu'elle tombe entre
//! les bornes du panneau (`_top_bound` 80, `_bot_bound` 336), ce que calcule son `_position` à
//! partir de son `y`. C'est donc le code qui pose chaque ligne et fait défiler : sept lignes
//! de 36 unités tiennent entre les bornes. Une ligne d'en-tête (`_is_header`) reste visible au
//! dessus, où qu'elle soit. Une ligne d'option a un carré (`RSM_selection_indicator`), plein
//! quand elle est le choix en cours (`_selected` à 2), absent à 1 ; une catégorie n'en a pas (0).
//!
//! Ce que le plugin fournit :
//! - les ethnies jouables : bit 0 des drapeaux de `RACE.DATA`. `FalloutNV.esm` en a quatre —
//!   « Afro-américain », « Asiatique », « Hispanique », « Blanc » ;
//! - les coiffures de chacune (`RACE.HNAM`, une quarantaine), chacune réservée ou non à un sexe
//!   par ses drapeaux (`HAIR.DATA`) ;
//! - leurs yeux (`RACE.ENAM`, quatre couleurs) ;
//! - la pilosité faciale : les éléments de visage (`HDPT`) jouables, dont certains, les
//!   « mixtes », n'ont pas de maillage et assemblent une moustache et un bouc (`HNAM`) ;
//! - les noms des catégories, dans les réglages : `sRSMRace`, `sRSMSex`, `sRSMHair`,
//!   `sRSMFacialHair`, `sRSMEyeColor`.
//!
//! Ne sont pas encore là : les curseurs du visage (forme, teinte, âge), qui passent par les
//! commandes de FaceGen (`si.ctl`), la couleur des cheveux, dont le jeu range les seize teintes
//! dans son exécutable et non dans le plugin, et le tirage aléatoire.

use super::pipboy::Row;
use super::tile::draw::HotSpot;
use super::tile::{TileId, Tiles};
use crate::formats::esm::{choice, Actor, EsmContents, FaceGen};
use crate::render::ui::Rect;

/// Le joueur, dans le plugin.
pub const PLAYER_BASE: u32 = 0x0000_0007;
/// Les sourcils que le plugin donne au joueur (`EyebrowM`), et ceux des femmes (`EyebrowF`). Ce
/// ne sont pas des choix : ni l'un ni l'autre n'est jouable, et le Reflectron ne les montre pas.
const BROWS: [u32; 2] = [0x000B_5BEA, 0x000B_6DE4];

/// Numéro de zone cliquable du bouton « Retour », après ceux des lignes.
pub const BACK: usize = 1_000;
/// Numéro de zone cliquable du bouton « OK ».
pub const DONE: usize = 1_001;

/// Hauteur d'une ligne de la liste (`height` du gabarit).
const ROW: f32 = 36.0;

/// Ce qu'on choisit au Reflectron.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Category {
    Race,
    Sex,
    Hair,
    FacialHair,
    Eyes,
}

impl Category {
    pub const ALL: [Category; 5] = [Category::Race, Category::Sex, Category::Hair, Category::FacialHair, Category::Eyes];

    /// Le réglage qui la nomme, et le nom à défaut.
    fn label(self) -> (&'static str, &'static str) {
        match self {
            Category::Race => ("sRSMRace", "Ethnie"),
            Category::Sex => ("sRSMSex", "Sexe"),
            Category::Hair => ("sRSMHair", "Style"),
            Category::FacialHair => ("sRSMFacialHair", "Pilosité faciale"),
            Category::Eyes => ("sRSMEyeColor", "Couleur des yeux"),
        }
    }

    pub fn name(self, esm: &EsmContents) -> String {
        let (setting, fallback) = self.label();
        esm.text(setting, fallback).to_string()
    }
}

/// L'apparence du joueur : ce que le Reflectron change sur son record.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Appearance {
    pub race: u32,
    pub female: bool,
    pub hair: u32,
    pub eyes: u32,
    /// La pilosité faciale choisie (`HDPT`), ou 0.
    #[serde(default)]
    pub beard: u32,
    pub hair_color: Option<[u8; 3]>,
    pub shape: Vec<f32>,
    pub asymmetry: Vec<f32>,
    pub tint: Vec<f32>,
}

impl Appearance {
    /// Le joueur tel que le plugin le déclare (`NPC_` 7) : un homme blanc, coiffé « Propre sur
    /// soi », aux yeux bleus.
    pub fn of_player(esm: &EsmContents) -> Option<Self> {
        let actor = esm.resolved_actor(PLAYER_BASE)?;
        let face = actor.face.clone().unwrap_or_default();
        let beard = actor.head_parts.iter().copied().find(|p| esm.head_parts.get(p).is_some_and(|h| h.flags & choice::PLAYABLE != 0));
        Some(Self {
            race: actor.race,
            female: actor.female,
            hair: actor.hair,
            eyes: actor.eyes,
            beard: beard.unwrap_or(0),
            hair_color: actor.hair_color,
            shape: face.shape,
            asymmetry: face.asymmetry,
            tint: face.tint,
        })
    }

    /// Le record du joueur, refait à cette apparence : ce que dessine la tête du Reflectron, et
    /// ce que lisent les conditions sur la race et le sexe du joueur.
    pub fn actor(&self, esm: &EsmContents) -> Option<Actor> {
        let mut actor = esm.resolved_actor(PLAYER_BASE)?;
        actor.race = self.race;
        actor.female = self.female;
        actor.hair = self.hair;
        actor.eyes = self.eyes;
        actor.hair_color = self.hair_color;
        actor.face = Some(FaceGen { shape: self.shape.clone(), asymmetry: self.asymmetry.clone(), tint: self.tint.clone() });
        actor.face_owner = 0;
        let mut parts = vec![BROWS[usize::from(self.female)]];
        if !self.female && self.beard != 0 {
            match esm.head_parts.get(&self.beard) {
                // Une barbe mixte n'a pas de maillage : ce sont ses éléments qu'on porte.
                Some(beard) if beard.model.is_empty() => parts.extend(&beard.parts),
                _ => parts.push(self.beard),
            }
        }
        actor.head_parts = parts;
        Some(actor)
    }
}

/// Les ethnies jouables, dans l'ordre du plugin.
fn races(esm: &EsmContents) -> Vec<u32> {
    let mut races: Vec<u32> = esm.races.iter().filter(|(_, r)| r.playable && !r.name.is_empty()).map(|(&f, _)| f).collect();
    // L'ordre du fichier n'est pas gardé par la table : celui des FormID le retrouve, à
    // l'exception près que « Blanc » (0x19) passerait devant. On range par nom, comme le jeu.
    races.sort_by(|a, b| esm.races[a].name.cmp(&esm.races[b].name));
    races
}

/// Ce que propose une catégorie : chaque choix, son nom et sa valeur.
pub fn options(esm: &EsmContents, appearance: &Appearance, category: Category) -> Vec<(String, u32)> {
    let race = esm.races.get(&appearance.race);
    match category {
        Category::Race => races(esm).into_iter().map(|r| (esm.races[&r].name.clone(), r)).collect(),
        Category::Sex => vec![
            (esm.text("sMale", "Masculin").to_string(), 0),
            (esm.text("sFemale", "Féminin").to_string(), 1),
        ],
        Category::Hair => race
            .map(|r| r.hairs.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|h| esm.hairs.get(h).map(|hair| (h, hair)))
            .filter(|(_, hair)| choice::offered(hair.flags, appearance.female) && !hair.name.is_empty())
            .map(|(&h, hair)| (hair.name.clone(), h))
            .collect(),
        Category::FacialHair if appearance.female => Vec::new(),
        Category::FacialHair => {
            let mut beards: Vec<(String, u32)> = esm
                .head_parts
                .iter()
                .filter(|(_, p)| choice::offered(p.flags, false) && !p.name.is_empty())
                .map(|(&f, p)| (p.name.clone(), f))
                .collect();
            beards.sort();
            // Le premier choix est de n'en porter aucune : c'est le visage du plugin. Le plugin
            // n'a pas de mot pour cela, le libellé est le nôtre.
            beards.insert(0, ("Aucune".to_string(), 0));
            beards
        }
        Category::Eyes => race
            .map(|r| r.eyes.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|e| esm.eye_features.get(e).map(|eye| (e, eye)))
            .filter(|(_, eye)| choice::offered(eye.flags, appearance.female))
            .map(|(&e, eye)| (eye.name.clone(), e))
            .collect(),
    }
}

/// La valeur que l'apparence porte pour une catégorie.
fn current(appearance: &Appearance, category: Category) -> u32 {
    match category {
        Category::Race => appearance.race,
        Category::Sex => u32::from(appearance.female),
        Category::Hair => appearance.hair,
        Category::FacialHair => appearance.beard,
        Category::Eyes => appearance.eyes,
    }
}

/// Applique un choix, et remet d'aplomb ce qu'il rend impossible : une coiffure d'homme sur une
/// femme, des yeux qu'une autre ethnie n'a pas, une barbe à une femme.
pub fn apply(esm: &EsmContents, appearance: &mut Appearance, category: Category, value: u32) {
    match category {
        Category::Race => appearance.race = value,
        Category::Sex => appearance.female = value != 0,
        Category::Hair => appearance.hair = value,
        Category::FacialHair => appearance.beard = value,
        Category::Eyes => appearance.eyes = value,
    }
    let Some(race) = esm.races.get(&appearance.race) else { return };
    if appearance.female {
        appearance.beard = 0;
    }
    let hairs = options(esm, appearance, Category::Hair);
    if !hairs.iter().any(|&(_, h)| h == appearance.hair) {
        appearance.hair = match race.hair(appearance.female) {
            0 => hairs.first().map_or(0, |&(_, h)| h),
            default => default,
        };
    }
    let eyes = options(esm, appearance, Category::Eyes);
    if !eyes.iter().any(|&(_, e)| e == appearance.eyes) {
        appearance.eyes = eyes.first().map_or(0, |&(_, e)| e);
    }
}

/// Le Reflectron ouvert : l'apparence en cours et où en est la liste.
#[derive(Debug, Clone)]
pub struct Reflectron {
    pub appearance: Appearance,
    /// La catégorie ouverte, ou `None` pour la liste des catégories.
    pub category: Option<Category>,
    /// Ligne choisie dans la liste montrée.
    pub cursor: usize,
    /// Ligne choisie dans la liste des catégories, pour y revenir.
    top: usize,
    /// Ouvert par une quête, qui attend la fermeture pour reprendre.
    pub quest: bool,
}

/// Le menu ne change que les cinq choix. Le visage de départ reste sur
/// la fiche tant qu'on n'a pas validé. Une ligne peut changer de rang
/// d'une langue à l'autre, d'où la valeur survolée.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Edit {
    values: [u32; Category::ALL.len()],
    category: Category,
    focus: Option<u32>,
}

/// Ce qu'un geste a fait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    Moved,
    Opened,
    /// L'apparence a changé : la tête est à refaire.
    Changed,
    Closed,
}

impl Reflectron {
    pub(crate) fn edit(&self, esm: &EsmContents) -> Edit {
        let category = self.category.unwrap_or_else(|| {
            Category::ALL.get(self.cursor).copied().unwrap_or(Category::Race)
        });
        Edit {
            values: Category::ALL.map(|c| current(&self.appearance, c)),
            category,
            focus: self.category.and_then(|c| {
                options(esm, &self.appearance, c).get(self.cursor).map(|row| row.1)
            }),
        }
    }

    pub(crate) fn resume(&mut self, esm: &EsmContents, edit: Edit) {
        // L'ethnie et le sexe précèdent les choix qui en dépendent.
        for (kind, id) in Category::ALL.into_iter().zip(edit.values) {
            if current(&self.appearance, kind) != id
                && options(esm, &self.appearance, kind).iter().any(|row| row.1 == id)
            {
                apply(esm, &mut self.appearance, kind, id);
            }
        }
        self.cursor = Category::ALL.iter().position(|&c| c == edit.category).unwrap_or(0);
        if let Some(id) = edit.focus && self.press(esm, self.cursor) == Outcome::Opened
            && let Some(row) = options(esm, &self.appearance, edit.category).iter().position(|o| o.1 == id)
        {
            self.cursor = row;
        }
    }

    pub fn new(appearance: Appearance, quest: bool) -> Self {
        Self { appearance, category: None, cursor: 0, top: 0, quest }
    }

    fn count(&self, esm: &EsmContents) -> usize {
        match self.category {
            None => Category::ALL.len(),
            Some(category) => options(esm, &self.appearance, category).len(),
        }
    }

    pub fn move_cursor(&mut self, esm: &EsmContents, delta: i32) -> Outcome {
        let count = self.count(esm).max(1) as i32;
        self.cursor = (self.cursor as i32 + delta).rem_euclid(count) as usize;
        Outcome::Moved
    }

    /// Valide la ligne `row` : ouvre une catégorie, ou y fait un choix.
    pub fn press(&mut self, esm: &EsmContents, row: usize) -> Outcome {
        match self.category {
            None => {
                let Some(&category) = Category::ALL.get(row) else { return Outcome::Nothing };
                let options = options(esm, &self.appearance, category);
                if options.is_empty() {
                    return Outcome::Nothing;
                }
                self.top = row;
                self.category = Some(category);
                let value = current(&self.appearance, category);
                self.cursor = options.iter().position(|&(_, v)| v == value).unwrap_or(0);
                Outcome::Opened
            }
            Some(category) => {
                let options = options(esm, &self.appearance, category);
                let Some(&(_, value)) = options.get(row) else { return Outcome::Nothing };
                self.cursor = row;
                if current(&self.appearance, category) == value {
                    return Outcome::Nothing;
                }
                apply(esm, &mut self.appearance, category, value);
                Outcome::Changed
            }
        }
    }

    /// « Retour » : de retour aux catégories.
    pub fn back(&mut self) -> Outcome {
        match self.category.take() {
            Some(_) => {
                self.cursor = self.top;
                Outcome::Closed
            }
            None => Outcome::Nothing,
        }
    }

    /// Ce que l'écran montre.
    pub fn view(&self, esm: &EsmContents) -> ReflectronView {
        let (header, rows) = match self.category {
            None => (
                esm.text("sRSMCustomize", "Personnaliser").to_string(),
                Category::ALL.iter().map(|c| (c.name(esm), None)).collect(),
            ),
            Some(category) => {
                let value = current(&self.appearance, category);
                let rows = options(esm, &self.appearance, category).into_iter().map(|(name, v)| (name, Some(v == value))).collect();
                (category.name(esm), rows)
            }
        };
        ReflectronView {
            header,
            rows,
            cursor: self.cursor,
            back: self.category.map(|_| esm.text("sBack", "Retour").to_string()),
            done: esm.text("sDone", "OK").to_string(),
        }
    }
}

/// Ce que l'écran du Reflectron montre.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReflectronView {
    pub header: String,
    /// Chaque ligne : son libellé, et pour une option, si c'est le choix en cours.
    pub rows: Vec<(String, Option<bool>)>,
    pub cursor: usize,
    /// Le libellé du bouton « Retour », quand une catégorie est ouverte.
    pub back: Option<String>,
    pub done: String,
}

/// L'écran du jeu, chargé.
pub struct ReflectronScreen {
    pub root: TileId,
    panel: TileId,
    header: Option<TileId>,
    items: Vec<TileId>,
    shown: Vec<Row>,
    up: Option<TileId>,
    down: Option<TileId>,
    back: Option<TileId>,
    done: Option<TileId>,
}

impl ReflectronScreen {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let root = tiles.load_menu("race_sex_menu.xml")?;
        let panel = tiles.find(root, "RSM_Background")?;
        // Le fichier pose le panneau en (930, 550), pour 500 unités de haut : lu comme un coin, il
        // déborderait de 90 sous les 960 de l'écran. Le jeu le dessine comme un menu « rendu »,
        // dont nous ne savons pas le cadre ; on le centre en hauteur, à la place que le fichier
        // lui donne en largeur.
        let height = tiles.num(panel, "height");
        tiles.set(panel, "y", ((960.0 - height) / 2.0).max(0.0));
        Some(Self {
            root,
            panel,
            header: None,
            items: Vec::new(),
            shown: Vec::new(),
            up: tiles.find(root, "RSM_scroll_up_target"),
            down: tiles.find(root, "RSM_scroll_down_target"),
            back: tiles.find(root, "RSM_back_button"),
            done: tiles.find(root, "RSM_next_button"),
        })
    }

    pub fn update(&mut self, tiles: &mut Tiles, view: &ReflectronView) {
        /// Le numéro de liste de toutes nos lignes : le menu ne montre qu'elle.
        const LIST: f32 = 1.0;
        tiles.set(self.root, "visible", true);
        tiles.set(self.root, "user0", LIST);

        let rows: Vec<Row> = view
            .rows
            .iter()
            .map(|(label, selected)| {
                let selected = match selected {
                    None => 0.0,
                    Some(false) => 1.0,
                    Some(true) => 2.0,
                };
                Row::new(label.as_str()).with("_selected", selected)
            })
            .collect();
        if self.shown != rows || self.header.is_none() {
            for item in self.items.drain(..).chain(self.header.take()) {
                tiles.remove(item);
            }
            if let Some(header) = tiles.instantiate(self.panel, "RSM_list_item_template") {
                tiles.set(header, "_is_header", true);
                tiles.set(header, "target", false);
                self.header = Some(header);
            }
            for row in &rows {
                let Some(item) = tiles.instantiate(self.panel, "RSM_list_item_template") else { break };
                tiles.set(item, "string", row.label.as_str());
                for (name, value) in &row.traits {
                    tiles.set(item, name, value.clone());
                }
                self.items.push(item);
            }
            self.shown = rows;
        }
        if let Some(header) = self.header {
            tiles.set(header, "string", view.header.as_str());
            tiles.set(header, "user0", LIST);
            tiles.set(header, "y", 20.0);
        }

        // Le défilement : la ligne choisie reste entre les bornes.
        let top = tiles.num(self.panel, "_top_bound");
        let bottom = tiles.num(self.panel, "_bot_bound");
        let visible = (((bottom - top) / ROW).floor() as usize).max(1);
        let first = view.cursor.saturating_sub(visible - 1).min(self.items.len().saturating_sub(visible));
        for (index, &item) in self.items.iter().enumerate() {
            tiles.set(item, "user0", LIST);
            tiles.set(item, "y", top + (index as f32 - first as f32) * ROW);
            tiles.set(item, "mouseover", if index == view.cursor { 1.0 } else { 0.0 });
        }
        if let Some(up) = self.up {
            tiles.set(up, "visible", first > 0);
        }
        if let Some(down) = self.down {
            tiles.set(down, "visible", first + visible < self.items.len());
        }
        if let Some(back) = self.back {
            tiles.set(back, "string", view.back.as_deref().unwrap_or(""));
            tiles.set(back, "visible", view.back.is_some());
        }
        if let Some(done) = self.done {
            tiles.set(done, "string", view.done.as_str());
        }
    }

    /// Les zones cliquables : chaque ligne par son rang, puis [`BACK`] et [`DONE`].
    pub fn hot(&self, hot: &[HotSpot]) -> Vec<(Rect, usize)> {
        let mut out = Vec::new();
        for spot in hot {
            if let Some(row) = self.items.iter().position(|&item| item == spot.tile) {
                out.push((spot.rect, row));
            } else if Some(spot.tile) == self.back {
                out.push((spot.rect, BACK));
            } else if Some(spot.tile) == self.done {
                out.push((spot.rect, DONE));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Feature, Hair, Race};

    /// Deux ethnies, trois coiffures dont une d'homme et une de femme, deux yeux, une barbe
    /// mixte faite de deux éléments.
    fn plugin() -> EsmContents {
        let mut esm = EsmContents::default();
        let race = |name: &str, eyes: Vec<u32>| Race {
            name: name.into(),
            playable: true,
            hairs: vec![0x100, 0x101, 0x102],
            eyes,
            default_hair: [0x100, 0x101],
            ..Race::default()
        };
        esm.races.insert(0x19, race("Blanc", vec![0x200, 0x201]));
        esm.races.insert(0x38e6, race("Asiatique", vec![0x201]));
        esm.races.insert(0x42bf, Race { name: "Vieux".into(), ..Race::default() });
        let hair = |name: &str, flags| Hair { model: "h.nif".into(), name: name.into(), flags, ..Hair::default() };
        esm.hairs.insert(0x100, hair("Pompadour", choice::PLAYABLE | choice::NOT_FEMALE));
        esm.hairs.insert(0x101, hair("Carré", choice::PLAYABLE | choice::NOT_MALE));
        esm.hairs.insert(0x102, hair("Calvitie", choice::PLAYABLE));
        let feature = |name: &str, parts: Vec<u32>, model: &str| Feature { name: name.into(), flags: choice::PLAYABLE, parts, model: model.into() };
        esm.eye_features.insert(0x200, feature("Bleu", vec![], ""));
        esm.eye_features.insert(0x201, feature("Vert", vec![], ""));
        esm.head_parts.insert(0x300, feature("Ronin", vec![0x301, 0x302], ""));
        esm.head_parts.insert(0x301, feature("Moustache", vec![], "m.nif"));
        esm.head_parts.insert(0x302, feature("Bouc", vec![], "b.nif"));
        esm.head_parts.insert(BROWS[0], Feature { name: "EyebrowM".into(), ..Feature::default() });
        esm.actors.insert(PLAYER_BASE, Actor { race: 0x19, hair: 0x100, eyes: 0x200, head_parts: vec![BROWS[0]], ..Actor::default() });
        esm
    }

    #[test]
    fn resuming_the_mirror_keeps_the_selection_and_the_cursor_separate() {
        let esm = plugin();
        let initial = Appearance::of_player(&esm).unwrap();
        let mut before = Reflectron::new(initial.clone(), true);
        before.press(&esm, 4);
        before.press(&esm, 1);
        before.move_cursor(&esm, -1);
        let saved = serde_json::to_vec(&before.edit(&esm)).unwrap();
        let mut after = Reflectron::new(initial, true);
        after.resume(&esm, serde_json::from_slice(&saved).unwrap());
        assert_eq!(after.category, Some(Category::Eyes));
        assert_eq!(after.cursor, 0);
        assert_eq!(after.appearance.eyes, 0x201);
        after.back();
        assert_eq!(after.cursor, 4);
    }

    #[test]
    fn missing_feature_keeps_the_current_one() {
        let mut esm = plugin();
        let initial = Appearance::of_player(&esm).unwrap();
        let mut before = Reflectron::new(initial.clone(), false);
        before.press(&esm, 4);
        before.press(&esm, 1);
        let edit = before.edit(&esm);
        esm.eye_features.remove(&0x201);
        let mut after = Reflectron::new(initial, false);
        after.resume(&esm, edit);
        assert_eq!(after.appearance.eyes, 0x200);
        assert_eq!(after.cursor, 0);
    }

    #[test]
    fn only_playable_races_sorted_by_name() {
        let esm = plugin();
        let me = Appearance::of_player(&esm).unwrap();
        let races = options(&esm, &me, Category::Race);
        assert_eq!(races, vec![("Asiatique".to_string(), 0x38e6), ("Blanc".to_string(), 0x19)]);
        assert_eq!(me.beard, 0, "les sourcils ne sont pas une barbe");
    }

    #[test]
    fn changing_sex_fixes_hair_and_beard() {
        let esm = plugin();
        let mut me = Appearance::of_player(&esm).unwrap();
        apply(&esm, &mut me, Category::FacialHair, 0x300);
        let actor = me.actor(&esm).unwrap();
        assert_eq!(actor.head_parts, vec![BROWS[0], 0x301, 0x302], "la barbe mixte porte ses deux éléments");
        apply(&esm, &mut me, Category::Sex, 1);
        assert!(me.female);
        assert_eq!(me.hair, 0x101, "la coiffure d'homme cède la place à celle de la race pour une femme");
        assert_eq!(me.beard, 0);
        assert_eq!(me.actor(&esm).unwrap().head_parts, vec![BROWS[1]]);
        assert!(options(&esm, &me, Category::FacialHair).is_empty());
    }

    #[test]
    fn changing_race_keeps_only_offered_eyes() {
        let esm = plugin();
        let mut me = Appearance::of_player(&esm).unwrap();
        apply(&esm, &mut me, Category::Race, 0x38e6);
        assert_eq!(me.eyes, 0x201, "l'ethnie n'a pas d'yeux bleus");
        assert_eq!(me.hair, 0x100, "la coiffure, elle, est proposée aussi");
    }

    #[test]
    fn navigating_categories_and_back() {
        let esm = plugin();
        let mut reflectron = Reflectron::new(Appearance::of_player(&esm).unwrap(), true);
        assert_eq!(reflectron.press(&esm, 4), Outcome::Opened);
        assert_eq!(reflectron.category, Some(Category::Eyes));
        assert_eq!(reflectron.cursor, 0, "le curseur part du choix en cours");
        assert_eq!(reflectron.press(&esm, 0), Outcome::Nothing, "déjà choisi");
        assert_eq!(reflectron.press(&esm, 1), Outcome::Changed);
        assert_eq!(reflectron.appearance.eyes, 0x201);
        let view = reflectron.view(&esm);
        assert_eq!(view.rows[1], ("Vert".to_string(), Some(true)));
        assert!(view.back.is_some());
        assert_eq!(reflectron.back(), Outcome::Closed);
        assert_eq!(reflectron.cursor, 4, "retour sur la catégorie quittée");
        assert!(reflectron.view(&esm).back.is_none());
    }
}
