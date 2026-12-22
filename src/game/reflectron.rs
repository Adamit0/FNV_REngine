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
//! - les visages prédéfinis : 80 `NPC_` marqués pour cela (bit 2 d'`ACBS`), dix par ethnie et par
//!   sexe ;
//! - les noms des curseurs de forme et de teinte, dont les directions sont dans un fichier de
//!   FaceGen (voir [`controls`]).
//!
//! Les quatre boutons de l'appareil sont quatre pages qu'on parcourt dans l'ordre — « 4. Style » est
//! la dernière —, d'où les deux boutons du panneau : « Retour », et « Suivant » ou « OK ».
//!
//! L'âge n'est pas encore là : il passe par des moyennes que `si.ctl` range après les curseurs.

pub mod controls;

use controls::Controls;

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
/// Numéro de zone cliquable du bouton « Suivant » ou « OK ».
pub const NEXT: usize = 1_001;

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

/// Une page du Reflectron. Les quatre premières sont les boutons de l'appareil, qu'on parcourt
/// dans l'ordre ; les autres s'ouvrent depuis elles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Page {
    #[default]
    Sex,
    Race,
    Face,
    Hair,
    HairStyle,
    HairColor,
    FacialHair,
    Eyes,
    /// Les parties du visage à modeler, puis les curseurs de l'une d'elles.
    Shape,
    ShapePart(u8),
    /// Les parties à teinter, puis les curseurs de l'une d'elles.
    Tone,
    TonePart(u8),
}

impl Page {
    /// Dans l'ordre des boutons, de gauche à droite.
    pub const TABS: [Page; 4] = [Page::Sex, Page::Race, Page::Face, Page::Hair];

    fn parent(self) -> Option<Page> {
        match self {
            Page::Sex | Page::Race | Page::Face | Page::Hair => None,
            Page::HairStyle | Page::HairColor | Page::FacialHair => Some(Page::Hair),
            Page::Eyes | Page::Shape | Page::Tone => Some(Page::Face),
            Page::ShapePart(_) => Some(Page::Shape),
            Page::TonePart(_) => Some(Page::Tone),
        }
    }

    /// Le bouton allumé quand cette page est ouverte, par son rang.
    pub fn tab(self) -> usize {
        let mut page = self;
        while let Some(parent) = page.parent() {
            page = parent;
        }
        Page::TABS.iter().position(|&tab| tab == page).unwrap_or(0)
    }

    /// Le choix que fait la page, si elle en propose une liste.
    fn category(self) -> Option<Category> {
        Some(match self {
            Page::Sex => Category::Sex,
            Page::Race => Category::Race,
            Page::HairStyle => Category::Hair,
            Page::FacialHair => Category::FacialHair,
            Page::Eyes => Category::Eyes,
            _ => return None,
        })
    }

    fn name(self, esm: &EsmContents) -> String {
        let (setting, fallback) = match self {
            Page::Sex => ("sRSMSex", "Sexe"),
            Page::Race => ("sRSMRace", "Ethnie"),
            Page::Face => ("sRSMFace", "Visage"),
            Page::Hair => ("sRSMHair", "Style"),
            Page::HairStyle => ("sRSMHairStyle", "Style de cheveux"),
            Page::HairColor => ("sRSMHairColor", "Coul. de cheveux"),
            Page::FacialHair => ("sRSMFacialHair", "Pilosité faciale"),
            Page::Eyes => ("sRSMEyeColor", "Couleur des yeux"),
            Page::Shape => ("sShape", "Forme"),
            Page::Tone => ("sTone", "Ton"),
            Page::ShapePart(part) => controls::PARTS.get(usize::from(part)).map_or(("", ""), |p| (p.0, p.1)),
            Page::TonePart(part) => controls::TONES.get(usize::from(part)).map_or(("", ""), |p| (p.0, p.1)),
        };
        esm.text(setting, fallback).to_string()
    }
}

/// Ce qu'un curseur règle.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Knob {
    Preset,
    HairColor(usize),
    Shape(usize),
    Tone(usize),
}

/// Ce que fait une ligne.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Deed {
    Open(Page),
    Choose(Category, u32),
    Slide(Knob),
    Random,
}

/// Les bornes d'un curseur, où il en est, et de combien il avance d'une flèche.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slider {
    pub value: f32,
    pub low: f32,
    pub high: f32,
    step: f32,
}

impl Slider {
    /// Combien de pas d'un bout à l'autre.
    pub fn steps(&self) -> f32 {
        (self.high - self.low) / self.step
    }
}

/// Le Reflectron ouvert : l'apparence en cours et où en est la liste.
pub struct Reflectron {
    pub appearance: Appearance,
    pub page: Page,
    /// Ligne choisie dans la page montrée.
    pub cursor: usize,
    /// Le visage prédéfini d'où l'on part, tant qu'on ne l'a pas retouché.
    preset: Option<usize>,
    controls: Controls,
    /// Le hasard des visages tirés au sort.
    seed: u64,
    /// Ouvert par une quête, qui attend la fermeture pour reprendre.
    pub quest: bool,
}

/// Une saisie en cours, pour la sauvegarde. Le visage de départ reste sur la fiche tant qu'on n'a
/// pas validé. `values` est ce que retenaient les parties d'avant les curseurs : l'ethnie, le sexe,
/// la coiffure, la barbe et les yeux.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Edit {
    #[serde(default)]
    appearance: Option<Appearance>,
    #[serde(default)]
    page: Page,
    #[serde(default)]
    cursor: usize,
    #[serde(default, skip_serializing)]
    values: Option<[u32; Category::ALL.len()]>,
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
    /// La dernière page est validée : on referme.
    Done,
}

/// Les visages que le plugin propose pour cette ethnie et ce sexe : dix de chaque.
fn presets(esm: &EsmContents, appearance: &Appearance) -> Vec<u32> {
    let fits = |a: &Actor| a.preset && a.race == appearance.race && a.female == appearance.female && a.face.is_some();
    let mut found: Vec<u32> = esm.actors.iter().filter(|(_, a)| fits(a)).map(|(&form, _)| form).collect();
    found.sort_unstable();
    found
}

impl Reflectron {
    pub(crate) fn edit(&self) -> Edit {
        Edit { appearance: Some(self.appearance.clone()), page: self.page, cursor: self.cursor, values: None }
    }

    pub(crate) fn resume(&mut self, esm: &EsmContents, edit: Edit) {
        // Une valeur que le plugin n'a plus cède la place à celle de la fiche.
        let own = self.appearance.clone();
        let wanted = match (edit.appearance, edit.values) {
            (Some(appearance), _) => {
                let wanted = Category::ALL.map(|c| current(&appearance, c));
                self.appearance = Appearance { race: own.race, female: own.female, hair: own.hair, eyes: own.eyes, beard: own.beard, ..appearance };
                wanted
            }
            (None, Some(values)) => values,
            (None, None) => return,
        };
        // L'ethnie et le sexe précèdent les choix qui en dépendent.
        for (kind, id) in Category::ALL.into_iter().zip(wanted) {
            if current(&self.appearance, kind) != id && options(esm, &self.appearance, kind).iter().any(|row| row.1 == id) {
                apply(esm, &mut self.appearance, kind, id);
            }
        }
        self.page = edit.page;
        if self.lines(esm).is_empty() {
            self.page = Page::TABS[edit.page.tab()];
        }
        self.cursor = edit.cursor.min(self.lines(esm).len().saturating_sub(1));
    }

    pub fn new(appearance: Appearance, controls: Controls, quest: bool) -> Self {
        let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seed = clock.map_or(1, |t| t.as_nanos() as u64) | 1;
        Self { appearance, page: Page::Sex, cursor: 0, preset: None, controls, seed, quest }
    }

    /// Les lignes de la page montrée : leur nom, et ce qu'elles font.
    fn lines(&self, esm: &EsmContents) -> Vec<(String, Deed)> {
        let link = |page: Page| (page.name(esm), Deed::Open(page));
        let text = |setting: &str, fallback: &str| esm.text(setting, fallback).to_string();
        if let Some(category) = self.page.category() {
            let options = options(esm, &self.appearance, category);
            return options.into_iter().map(|(name, value)| (name, Deed::Choose(category, value))).collect();
        }
        match self.page {
            Page::Hair => {
                let mut lines = vec![link(Page::HairStyle), link(Page::HairColor)];
                if !options(esm, &self.appearance, Category::FacialHair).is_empty() {
                    lines.push(link(Page::FacialHair));
                }
                lines
            }
            Page::HairColor => [("sRSMRedAbbrev", "R :"), ("sRSMGreenAbbrev", "V :"), ("sRSMBlueAbbrev", "B :")]
                .into_iter()
                .enumerate()
                .map(|(channel, (setting, fallback))| (text(setting, fallback), Deed::Slide(Knob::HairColor(channel))))
                .collect(),
            Page::Face => {
                let mut lines = Vec::new();
                if !presets(esm, &self.appearance).is_empty() {
                    lines.push((text("sRSMPreset", "Sél. :"), Deed::Slide(Knob::Preset)));
                    lines.push((text("sRSMRandomize", "Aléatoire"), Deed::Random));
                }
                if !self.controls.shape.is_empty() {
                    lines.extend([link(Page::Shape), link(Page::Tone)]);
                }
                lines.push(link(Page::Eyes));
                lines
            }
            Page::Shape => (0..controls::PARTS.len()).map(|part| link(Page::ShapePart(part as u8))).collect(),
            Page::Tone => {
                // La barbe rasée de près, dernière de la liste, ne se propose qu'aux hommes.
                let count = controls::TONES.len() - usize::from(self.appearance.female);
                (0..count).map(|part| link(Page::TonePart(part as u8))).collect()
            }
            Page::ShapePart(part) => {
                let sliders = controls::shapes(esm, &self.controls, usize::from(part));
                sliders.into_iter().map(|(rank, name)| (name, Deed::Slide(Knob::Shape(rank)))).collect()
            }
            Page::TonePart(part) => {
                let sliders = controls::tones(esm, &self.controls, usize::from(part));
                sliders.into_iter().map(|(rank, name)| (name, Deed::Slide(Knob::Tone(rank)))).collect()
            }
            _ => Vec::new(),
        }
    }

    fn slider(&self, esm: &EsmContents, knob: Knob) -> Slider {
        let (value, low, high, step) = match knob {
            Knob::Preset => (self.preset.map_or(0.0, |p| p as f32 + 1.0), 0.0, presets(esm, &self.appearance).len() as f32, 1.0),
            Knob::HairColor(channel) => (f32::from(self.appearance.hair_color.unwrap_or_default()[channel]), 0.0, 255.0, 5.0),
            Knob::Shape(rank) => (self.controls.shape[rank].value(&self.appearance.shape), -controls::REACH, controls::REACH, 0.5),
            Knob::Tone(rank) => (self.controls.tone[rank].value(&self.appearance.tint), -controls::REACH, controls::REACH, 0.5),
        };
        Slider { value: value.clamp(low, high), low, high, step }
    }

    /// Le curseur de cette ligne, si elle en a un.
    pub fn slider_of(&self, esm: &EsmContents, row: usize) -> Option<Slider> {
        match self.lines(esm).get(row)?.1 {
            Deed::Slide(knob) => Some(self.slider(esm, knob)),
            _ => None,
        }
    }

    /// Mène le curseur de cette ligne à `value`, arrondi à son pas.
    pub fn slide(&mut self, esm: &EsmContents, row: usize, value: f32) -> Outcome {
        let Some(&(_, Deed::Slide(knob))) = self.lines(esm).get(row) else { return Outcome::Nothing };
        self.cursor = row;
        let slider = self.slider(esm, knob);
        let value = ((value / slider.step).round() * slider.step).clamp(slider.low, slider.high);
        if (value - slider.value).abs() < slider.step * 0.5 {
            return Outcome::Nothing;
        }
        match knob {
            Knob::Preset => return self.take_preset(esm, (value as usize).max(1) - 1),
            Knob::HairColor(channel) => {
                self.appearance.hair_color.get_or_insert_default()[channel] = value as u8;
            }
            Knob::Shape(rank) => self.controls.shape[rank].set(&mut self.appearance.shape, value),
            Knob::Tone(rank) => self.controls.tone[rank].set(&mut self.appearance.tint, value),
        }
        if !matches!(knob, Knob::HairColor(_)) {
            self.preset = None;
        }
        Outcome::Changed
    }

    /// Pousse le curseur de cette ligne de quelques pas.
    pub fn nudge(&mut self, esm: &EsmContents, row: usize, steps: f32) -> Outcome {
        match self.slider_of(esm, row) {
            // Le premier pas depuis un curseur entre deux crans le mène au cran, et pas au suivant.
            Some(slider) => self.slide(esm, row, slider.value + steps * slider.step),
            None => Outcome::Nothing,
        }
    }

    /// Prend un visage prédéfini : ses traits et son teint. Les cheveux et les yeux restent.
    fn take_preset(&mut self, esm: &EsmContents, number: usize) -> Outcome {
        let presets = presets(esm, &self.appearance);
        let Some(face) = presets.get(number).and_then(|form| esm.actors[form].face.clone()) else { return Outcome::Nothing };
        if self.preset == Some(number) {
            return Outcome::Nothing;
        }
        self.preset = Some(number);
        self.appearance.shape = face.shape;
        self.appearance.asymmetry = face.asymmetry;
        self.appearance.tint = face.tint;
        Outcome::Changed
    }

    /// Un nombre au hasard dans [0, 1[ (xorshift).
    fn chance(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Un visage au hasard : un point entre trois visages prédéfinis. Des coefficients tirés un à
    /// un donneraient des monstres, là où un mélange de visages reste un visage.
    fn randomize(&mut self, esm: &EsmContents) -> Outcome {
        let presets = presets(esm, &self.appearance);
        if presets.is_empty() {
            return Outcome::Nothing;
        }
        let mut face = FaceGen::default();
        let mut shares: [f32; 3] = std::array::from_fn(|_| self.chance() + 0.05);
        let total: f32 = shares.iter().sum();
        shares.iter_mut().for_each(|share| *share /= total);
        for share in shares {
            let pick = presets[((self.chance() * presets.len() as f32) as usize).min(presets.len() - 1)];
            let Some(other) = &esm.actors[&pick].face else { continue };
            for (to, from) in [(&mut face.shape, &other.shape), (&mut face.asymmetry, &other.asymmetry), (&mut face.tint, &other.tint)] {
                to.resize(to.len().max(from.len()), 0.0);
                to.iter_mut().zip(from).for_each(|(to, from)| *to += from * share);
            }
        }
        self.preset = None;
        self.appearance.shape = face.shape;
        self.appearance.asymmetry = face.asymmetry;
        self.appearance.tint = face.tint;
        Outcome::Changed
    }

    pub fn move_cursor(&mut self, esm: &EsmContents, delta: i32) -> Outcome {
        let count = self.lines(esm).len().max(1) as i32;
        self.cursor = (self.cursor as i32 + delta).rem_euclid(count) as usize;
        Outcome::Moved
    }

    /// Ouvre une page, le curseur sur le choix en cours.
    pub fn open(&mut self, esm: &EsmContents, page: Page) -> Outcome {
        self.page = page;
        self.cursor = page.category().map_or(0, |category| {
            let value = current(&self.appearance, category);
            options(esm, &self.appearance, category).iter().position(|&(_, v)| v == value).unwrap_or(0)
        });
        Outcome::Opened
    }

    /// Valide la ligne `row` : ouvre une page, ou fait un choix.
    pub fn press(&mut self, esm: &EsmContents, row: usize) -> Outcome {
        let Some(&(_, deed)) = self.lines(esm).get(row) else { return Outcome::Nothing };
        self.cursor = row;
        match deed {
            Deed::Open(page) => self.open(esm, page),
            Deed::Slide(_) => Outcome::Nothing,
            Deed::Random => self.randomize(esm),
            Deed::Choose(category, value) => {
                if current(&self.appearance, category) == value {
                    return Outcome::Nothing;
                }
                apply(esm, &mut self.appearance, category, value);
                // Le teint et les traits vont avec l'ethnie et le sexe : on repart du premier
                // visage que le plugin leur donne.
                if matches!(category, Category::Race | Category::Sex) {
                    self.preset = None;
                    self.take_preset(esm, 0);
                }
                Outcome::Changed
            }
        }
    }

    /// « Retour » : d'où l'on vient, ou le bouton précédent de l'appareil.
    pub fn back(&mut self, esm: &EsmContents) -> Outcome {
        let left = self.page;
        let to = match left.parent() {
            Some(parent) => parent,
            None if left.tab() > 0 => Page::TABS[left.tab() - 1],
            None => return Outcome::Nothing,
        };
        self.open(esm, to);
        if let Some(row) = self.lines(esm).iter().position(|&(_, deed)| deed == Deed::Open(left)) {
            self.cursor = row;
        }
        Outcome::Closed
    }

    /// « Suivant », ou « OK » sur le dernier bouton de l'appareil.
    pub fn next(&mut self, esm: &EsmContents) -> Outcome {
        match Page::TABS.get(self.page.tab() + 1) {
            Some(&page) => self.open(esm, page),
            None => Outcome::Done,
        }
    }

    /// Ce que l'écran montre.
    pub fn view(&self, esm: &EsmContents) -> ReflectronView {
        let name = self.page.name(esm);
        let tab = self.page.tab();
        let rows = self.lines(esm).into_iter().map(|(label, deed)| match deed {
            Deed::Choose(category, value) => ViewRow { label, chosen: Some(current(&self.appearance, category) == value), slider: None },
            Deed::Slide(knob) => ViewRow { label, chosen: None, slider: Some(self.slider(esm, knob)) },
            // Le chevron dit qu'il y a une page derrière, comme dans le jeu.
            Deed::Open(_) => ViewRow { label: format!("{label} >"), chosen: None, slider: None },
            Deed::Random => ViewRow { label, chosen: None, slider: None },
        });
        ReflectronView {
            header: if self.page.parent().is_none() { format!("{}. {name}", tab + 1) } else { name },
            rows: rows.collect(),
            cursor: self.cursor,
            back: (self.page != Page::Sex).then(|| esm.text("sBack", "Retour").to_string()),
            next: match tab + 1 == Page::TABS.len() {
                true => esm.text("sDone", "OK").to_string(),
                false => esm.text("sNext", "Suivant").to_string(),
            },
            tab,
        }
    }
}

/// Une ligne de l'écran.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ViewRow {
    pub label: String,
    /// Pour une option, si c'est le choix en cours.
    pub chosen: Option<bool>,
    pub slider: Option<Slider>,
}

/// Ce que l'écran du Reflectron montre.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReflectronView {
    pub header: String,
    pub rows: Vec<ViewRow>,
    pub cursor: usize,
    /// Le libellé du bouton « Retour », quand on peut revenir.
    pub back: Option<String>,
    pub next: String,
    /// Le bouton allumé sur l'appareil.
    pub tab: usize,
}

/// Ce que désigne une zone cliquable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hot {
    Row(usize),
    /// Les deux flèches d'un curseur, et sa barre de part et d'autre du repère.
    Less(usize),
    More(usize),
    Down(usize),
    Up(usize),
    /// Le repère lui-même, qu'on fait glisser.
    Grip(usize),
    Back,
    Next,
    Tab(usize),
    /// Le miroir : on y tourne la tête.
    Mirror,
}

impl Hot {
    /// Les menus de la parole se partagent des zones numérotées.
    fn code(self) -> usize {
        match self {
            Hot::Row(row) => row,
            Hot::Back => BACK,
            Hot::Next => NEXT,
            Hot::Mirror => NEXT + 1,
            Hot::Tab(tab) => NEXT + 10 + tab,
            Hot::Less(row) => 2_000 + row,
            Hot::More(row) => 3_000 + row,
            Hot::Down(row) => 4_000 + row,
            Hot::Up(row) => 5_000 + row,
            Hot::Grip(row) => 6_000 + row,
        }
    }

    pub fn from_code(code: usize) -> Self {
        let row = code % 1_000;
        match code / 1_000 {
            0 => Hot::Row(code),
            1 if code == BACK => Hot::Back,
            1 if code == NEXT => Hot::Next,
            1 if code == NEXT + 1 => Hot::Mirror,
            1 => Hot::Tab(code - NEXT - 10),
            2 => Hot::Less(row),
            3 => Hot::More(row),
            4 => Hot::Down(row),
            5 => Hot::Up(row),
            _ => Hot::Grip(row),
        }
    }
}

/// Où tombent les parties de l'appareil à l'écran.
///
/// Le modèle (`nv_reflectron_ui.nif`) mesure 38 unités de large ; sa face regarde −Y. Tout ce qui
/// suit a été lu sur ses sommets : le miroir est un trou ovale dans la façade, l'écran un verre
/// bombé, et les quatre boutons sont alignés sous le miroir. Le cadrage est celui du jeu : dans une
/// image de 1 521 × 980, l'ovale y va de 385 à 848 et l'écran de 930 à 1 205, soit 27 unités de
/// haut, centrées un peu à gauche du milieu de l'appareil.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    size: [f32; 2],
    /// Demi-hauteur du champ, en unités, à la distance de l'appareil.
    half: f32,
}

impl Frame {
    /// Le point de l'appareil qu'on regarde : x vers la droite, z vers le haut.
    pub const CENTER: [f32; 2] = [-1.2, 0.1];
    /// De loin, au téléobjectif : de près, l'épaisseur de la façade cacherait le bord du miroir.
    pub const DISTANCE: f32 = 76.6;
    /// Milieu et demi-axes de l'ovale.
    pub const MIRROR: ([f32; 2], [f32; 2]) = ([-5.0, 1.1], [6.3, 8.0]);
    /// L'écran, et de combien son verre avance vers le joueur.
    const SCREEN: ([f32; 2], [f32; 2], f32) = ([7.48, -0.2], [3.9, 6.42], 1.9);
    /// Les boutons, dans l'ordre des pages, et leur rayon.
    #[expect(clippy::approx_constant, reason = "-6,28 est l’abscisse mesurée du deuxième bouton, pas un angle")]
    pub const LAMPS: ([[f32; 2]; 4], f32) = ([[-9.14, -9.2], [-6.28, -9.2], [-3.54, -9.2], [-0.71, -9.2]], 1.25);

    pub fn new(width: f32, height: f32) -> Self {
        let aspect = width / height.max(1.0);
        // Sur un écran étroit, on recule jusqu'à ce que l'appareil tienne en largeur.
        Self { size: [width, height], half: (27.0f32).max(38.0 / aspect) / 2.0 }
    }

    /// Le champ vertical de la caméra, en degrés.
    pub fn field(&self) -> f32 {
        2.0 * (self.half / Self::DISTANCE).atan().to_degrees()
    }

    /// Un rectangle de l'appareil, donné par son milieu et ses demi-côtés, `near` unités devant.
    fn rect(&self, center: [f32; 2], half: [f32; 2], near: f32) -> Rect {
        let unit = self.size[1] / (2.0 * self.half) * Self::DISTANCE / (Self::DISTANCE - near);
        let x = self.size[0] / 2.0 + (center[0] - half[0] - Self::CENTER[0]) * unit;
        let y = self.size[1] / 2.0 - (center[1] + half[1] - Self::CENTER[1]) * unit;
        Rect::new(x, y, 2.0 * half[0] * unit, 2.0 * half[1] * unit)
    }

    /// De combien le menu est plus étiré en hauteur qu'en largeur : le jeu le dessine dans une
    /// texture qu'il plaque sur le verre, plus haut que large. Sur sa capture, une ligne de 320 sur
    /// 36 y occupe 270 pixels sur 42.
    pub const TALL: f32 = 1.39;

    /// Où poser le menu : son panneau, large de 340 et posé par le fichier en (930, 230), sur
    /// l'écran de l'appareil. Rend l'origine et l'échelle ; l'étirement part du haut du verre.
    pub fn panel(&self) -> ([f32; 2], f32) {
        let (center, half, near) = Self::SCREEN;
        let glass = self.rect(center, half, near);
        let scale = glass.width / 340.0;
        ([glass.x - 930.0 * scale, glass.y - PANEL_TOP * scale], scale)
    }

    /// Le haut du verre, d'où part l'étirement.
    pub fn top(&self) -> f32 {
        let (center, half, near) = Self::SCREEN;
        self.rect(center, half, near).y
    }

    /// Ce qui se clique hors de l'écran : les boutons et le miroir.
    fn hot(&self) -> impl Iterator<Item = (Rect, usize)> + '_ {
        let (lamps, radius) = Self::LAMPS;
        let lamps = lamps.into_iter().enumerate().map(move |(tab, at)| (self.rect(at, [radius; 2], 0.5), Hot::Tab(tab).code()));
        lamps.chain([(self.rect(Self::MIRROR.0, Self::MIRROR.1, 0.0), Hot::Mirror.code())])
    }
}

/// Où le panneau commence, dans les 960 de haut du fichier.
const PANEL_TOP: f32 = 230.0;

/// Une ligne affichée : son nœud, et pour un curseur ses zones cliquables.
struct Item {
    tile: TileId,
    height: f32,
    zones: Vec<(TileId, Hot)>,
}

/// L'écran du jeu, chargé.
pub struct ReflectronScreen {
    pub root: TileId,
    panel: TileId,
    header: Option<TileId>,
    items: Vec<Item>,
    /// Ce que montrent les lignes, hors la position des curseurs, qui change sans les refaire.
    shown: Vec<(String, Option<bool>, bool)>,
    up: Option<TileId>,
    down: Option<TileId>,
    back: Option<TileId>,
    next: Option<TileId>,
}

impl ReflectronScreen {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let root = tiles.load_menu("race_sex_menu.xml")?;
        let panel = tiles.find(root, "RSM_Background")?;
        // Le fichier pose le panneau en (930, 550), pour 500 unités de haut : c'est un menu
        // « rendu », que le jeu plaque sur l'écran de l'appareil. On le remonte pour qu'il tienne
        // dans les 960 unités, et `Frame::panel` le met à sa place.
        tiles.set(panel, "y", PANEL_TOP);
        // Son fond est l'écran lui-même.
        tiles.set(panel, "filename", "");
        // Les deux flèches des curseurs, que le code fournit.
        tiles.set(root, "user1", "<");
        tiles.set(root, "user2", ">");
        Some(Self {
            root,
            panel,
            header: None,
            items: Vec::new(),
            shown: Vec::new(),
            up: tiles.find(root, "RSM_scroll_up_target"),
            down: tiles.find(root, "RSM_scroll_down_target"),
            back: tiles.find(root, "RSM_back_button"),
            next: tiles.find(root, "RSM_next_button"),
        })
    }

    fn item(&self, tiles: &mut Tiles, rank: usize, row: &ViewRow) -> Option<Item> {
        let template = if row.slider.is_some() { "RSM_slider_option_template" } else { "RSM_list_item_template" };
        let tile = tiles.instantiate(self.panel, template)?;
        tiles.set(tile, "string", row.label.as_str());
        let mut zones = Vec::new();
        if row.slider.is_some() {
            let parts = [
                ("RSM_slider_arrow_left", Hot::Less(rank)),
                ("RSM_slider_arrow_right", Hot::More(rank)),
                ("RSM_slider_marker", Hot::Grip(rank)),
                ("RSM_slider_bar_left", Hot::Down(rank)),
                ("RSM_slider_bar_right", Hot::Up(rank)),
            ];
            zones.extend(parts.into_iter().filter_map(|(name, hot)| Some((tiles.find(tile, name)?, hot))));
        } else {
            tiles.set(tile, "_selected", match row.chosen {
                None => 0.0,
                Some(false) => 1.0,
                Some(true) => 2.0,
            });
        }
        Some(Item { tile, height: tiles.num(tile, "height").max(1.0), zones })
    }

    pub fn update(&mut self, tiles: &mut Tiles, view: &ReflectronView) {
        /// Le numéro de liste de toutes nos lignes : le menu ne montre qu'elle.
        const LIST: f32 = 1.0;
        tiles.set(self.root, "visible", true);
        tiles.set(self.root, "user0", LIST);

        let rows: Vec<_> = view.rows.iter().map(|row| (row.label.clone(), row.chosen, row.slider.is_some())).collect();
        if self.shown != rows || self.header.is_none() {
            for tile in self.items.drain(..).map(|item| item.tile).chain(self.header.take()) {
                tiles.remove(tile);
            }
            if let Some(header) = tiles.instantiate(self.panel, "RSM_list_item_template") {
                tiles.set(header, "_is_header", true);
                tiles.set(header, "target", false);
                self.header = Some(header);
            }
            for (rank, row) in view.rows.iter().enumerate() {
                let Some(item) = self.item(tiles, rank, row) else { break };
                self.items.push(item);
            }
            self.shown = rows;
        }
        if let Some(header) = self.header {
            tiles.set(header, "string", view.header.as_str());
            tiles.set(header, "user0", LIST);
            tiles.set(header, "y", 29.0);
        }
        for (item, slider) in self.items.iter().zip(&view.rows).filter_map(|(item, row)| Some((item, row.slider?))) {
            tiles.set(item.tile, "user2", slider.low);
            tiles.set(item.tile, "user3", slider.high);
            tiles.set(item.tile, "user1", slider.value);
            // Un visage retouché n'est plus aucun des visages prédéfinis.
            let shown = match slider.value {
                0.0 if slider.step == 1.0 => "-".to_string(),
                // Entre deux traits, un nombre ne dirait rien, et les noms longs prennent la ligne.
                _ if slider.step < 1.0 => String::new(),
                value => format!("{value:.0}"),
            };
            tiles.set(item.tile, "user5", shown.as_str());
        }

        // Le défilement : la ligne choisie reste entre les bornes.
        let top = tiles.num(self.panel, "_top_bound");
        let room = tiles.num(self.panel, "_bot_bound") - top;
        let heights: Vec<f32> = self.items.iter().map(|item| item.height).collect();
        let (first, last) = window(&heights, view.cursor, room);
        let above: f32 = heights[..first].iter().sum();
        let mut y = top - above;
        for (index, item) in self.items.iter().enumerate() {
            tiles.set(item.tile, "user0", LIST);
            tiles.set(item.tile, "y", y);
            tiles.set(item.tile, "mouseover", if index == view.cursor { 1.0 } else { 0.0 });
            y += item.height;
        }
        if let Some(up) = self.up {
            tiles.set(up, "visible", first > 0);
        }
        if let Some(down) = self.down {
            tiles.set(down, "visible", last < self.items.len());
        }
        if let Some(back) = self.back {
            tiles.set(back, "string", view.back.as_deref().unwrap_or(""));
            tiles.set(back, "visible", view.back.is_some());
        }
        if let Some(next) = self.next {
            tiles.set(next, "string", view.next.as_str());
        }
    }

    /// Les zones cliquables, codées par [`Hot`]. Celles d'un curseur passent avant sa ligne, qui
    /// les contient.
    pub fn hot(&self, hot: &[HotSpot], frame: &Frame) -> Vec<(Rect, usize)> {
        let mut fine = Vec::new();
        let mut rows = Vec::new();
        let tall = |rect: Rect| Rect::new(rect.x, frame.top() + (rect.y - frame.top()) * Frame::TALL, rect.width, rect.height * Frame::TALL);
        for spot in hot {
            let zone = self.items.iter().flat_map(|item| &item.zones).find(|zone| zone.0 == spot.tile);
            if let Some((_, zone)) = zone {
                // Le repère d'abord : il est posé sur la barre.
                let at = if matches!(zone, Hot::Grip(_)) { 0 } else { fine.len() };
                fine.insert(at, (tall(spot.rect), zone.code()));
            } else if let Some(row) = self.items.iter().position(|item| item.tile == spot.tile) {
                rows.push((tall(spot.rect), Hot::Row(row).code()));
            } else if Some(spot.tile) == self.back {
                rows.push((tall(spot.rect), BACK));
            } else if Some(spot.tile) == self.next {
                rows.push((tall(spot.rect), NEXT));
            }
        }
        fine.into_iter().chain(rows).chain(frame.hot()).collect()
    }
}

/// Les lignes à montrer dans `room` unités : la première et celle d'après la dernière. La ligne
/// `cursor` en est toujours, et la liste ne laisse pas de vide en bas quand elle peut le remplir.
fn window(heights: &[f32], cursor: usize, room: f32) -> (usize, usize) {
    let fits = |first: usize| {
        let mut left = room + 0.01;
        first + heights[first..].iter().take_while(|&&h| { left -= h; left >= 0.0 }).count()
    };
    let cursor = cursor.min(heights.len().saturating_sub(1));
    let first = (0..=cursor).find(|&first| fits(first) > cursor).unwrap_or(cursor);
    (first, fits(first))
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

    fn reflectron(esm: &EsmContents) -> Reflectron {
        // Deux curseurs de forme et un de teinte, chacun sur son axe.
        let axis = |rank: usize| (0..3).map(|i| if i == rank { 1.0f32 } else { 0.0 }).collect::<Vec<_>>();
        let mut file = b"FRCTL001\0\0\0\0\0\0\0\0".to_vec();
        for size in [3u32, 0, 3, 0] {
            file.extend(size.to_le_bytes());
        }
        for names in [&["Nose - down / up", "Jaw - wide / thin"][..], &[], &["Skin Shade"], &[]] {
            file.extend((names.len() as u32).to_le_bytes());
            for (rank, name) in names.iter().enumerate() {
                axis(rank).iter().for_each(|a| file.extend(a.to_le_bytes()));
                file.extend((name.len() as u32).to_le_bytes());
                file.extend(name.as_bytes());
            }
        }
        Reflectron::new(Appearance::of_player(esm).unwrap(), Controls::read(&file).unwrap(), true)
    }

    /// Le même plugin, avec deux visages prédéfinis pour les hommes blancs et un pour les femmes.
    fn plugin_with_faces() -> EsmContents {
        let mut esm = plugin();
        for (form, female, nose) in [(0x500, false, 4.0), (0x501, false, -4.0), (0x502, true, 1.0)] {
            let face = FaceGen { shape: vec![nose, 0.0, 0.0], asymmetry: vec![], tint: vec![nose; 3] };
            esm.actors.insert(form, Actor { race: 0x19, female, preset: true, face: Some(face), ..Actor::default() });
        }
        esm.texts.insert("srsmshapeoption01".into(), "Bas/Haut".into());
        esm
    }

    #[test]
    fn a_saved_edit_comes_back_where_it_was() {
        let esm = plugin_with_faces();
        let mut before = reflectron(&esm);
        before.open(&esm, Page::Eyes);
        before.press(&esm, 1);
        before.move_cursor(&esm, -1);
        before.controls.shape[0].set(&mut before.appearance.shape, 2.0);
        let saved = serde_json::to_vec(&before.edit()).unwrap();
        let mut after = reflectron(&esm);
        after.resume(&esm, serde_json::from_slice(&saved).unwrap());
        assert_eq!((after.page, after.cursor), (Page::Eyes, 0));
        assert_eq!(after.appearance, before.appearance);
        after.back(&esm);
        assert_eq!(after.page, Page::Face);
    }

    #[test]
    fn an_edit_from_before_the_sliders_keeps_its_choices() {
        let esm = plugin();
        let old = r#"{"values":[25,0,256,768,513],"category":"Eyes","focus":512}"#;
        let mut after = reflectron(&esm);
        after.resume(&esm, serde_json::from_str(old).unwrap());
        assert_eq!((after.appearance.eyes, after.appearance.beard), (0x201, 0x300));
    }

    #[test]
    fn missing_feature_keeps_the_current_one() {
        let mut esm = plugin();
        let mut before = reflectron(&esm);
        before.open(&esm, Page::Eyes);
        before.press(&esm, 1);
        let edit = before.edit();
        esm.eye_features.remove(&0x201);
        let mut after = reflectron(&esm);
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
    fn the_four_buttons_follow_each_other() {
        let esm = plugin_with_faces();
        let mut it = reflectron(&esm);
        assert!(it.view(&esm).back.is_none(), "rien avant la première page");
        assert_eq!(it.back(&esm), Outcome::Nothing);
        for tab in 1..4 {
            assert_eq!(it.next(&esm), Outcome::Opened);
            assert_eq!(it.view(&esm).tab, tab);
        }
        assert_eq!(it.view(&esm).header, "4. Style");
        it.press(&esm, 0);
        assert_eq!(it.page, Page::HairStyle);
        assert_eq!(it.view(&esm).tab, 3, "le bouton reste allumé dans ses sous-pages");
        assert_eq!(it.next(&esm), Outcome::Done);
        assert_eq!(it.back(&esm), Outcome::Closed);
        it.press(&esm, 1);
        it.back(&esm);
        assert_eq!((it.page, it.cursor), (Page::Hair, 1), "retour sur la ligne quittée");
    }

    #[test]
    fn choosing_a_sex_takes_a_face_that_goes_with_it() {
        let esm = plugin_with_faces();
        let mut it = reflectron(&esm);
        assert_eq!(it.press(&esm, 1), Outcome::Changed);
        assert!(it.appearance.female);
        assert_eq!(it.appearance.shape, vec![1.0, 0.0, 0.0]);
        assert_eq!(it.press(&esm, 1), Outcome::Nothing, "déjà choisi");
    }

    #[test]
    fn sliders_change_the_face_and_leave_the_preset() {
        let esm = plugin_with_faces();
        let mut it = reflectron(&esm);
        it.open(&esm, Page::Face);
        assert_eq!(it.nudge(&esm, 0, 1.0), Outcome::Changed, "premier visage prédéfini");
        assert_eq!(it.appearance.shape[0], 4.0);
        assert_eq!(it.nudge(&esm, 0, 1.0), Outcome::Changed);
        assert_eq!(it.appearance.shape[0], -4.0);
        assert_eq!(it.nudge(&esm, 0, 1.0), Outcome::Nothing, "il n'y en a que deux");
        it.open(&esm, Page::ShapePart(4));
        let view = it.view(&esm);
        assert_eq!(view.rows.len(), 1, "un curseur sans nom ne se montre pas");
        assert_eq!(it.slide(&esm, 0, 99.0), Outcome::Changed);
        assert_eq!(it.appearance.shape[0], controls::REACH);
        it.open(&esm, Page::Face);
        assert_eq!(it.slider_of(&esm, 0).unwrap().value, 0.0, "ce n'est plus un visage prédéfini");
        assert_eq!(it.press(&esm, 1), Outcome::Changed, "au hasard");
        // Le mélange de 4 et de 4 arrondit parfois à 4,0000005.
        assert!(it.appearance.shape[0].abs() <= 4.0001, "entre deux visages : {:?}", it.appearance.shape);
        it.open(&esm, Page::HairColor);
        assert_eq!(it.slide(&esm, 2, 200.0), Outcome::Changed);
        assert_eq!(it.appearance.hair_color, Some([0, 0, 200]));
    }

    #[test]
    fn the_list_scrolls_with_lines_of_different_heights() {
        let sliders = [64.0; 6];
        assert_eq!(window(&sliders, 0, 256.0), (0, 4));
        assert_eq!(window(&sliders, 4, 256.0), (1, 5));
        assert_eq!(window(&sliders, 5, 256.0), (2, 6));
        assert_eq!(window(&[64.0, 36.0, 36.0], 2, 256.0), (0, 3));
        assert_eq!(window(&[], 3, 256.0), (0, 0));
    }

    #[test]
    fn hot_zones_survive_their_code() {
        for hot in [Hot::Row(41), Hot::Less(3), Hot::More(0), Hot::Down(9), Hot::Up(1), Hot::Grip(7), Hot::Back, Hot::Next, Hot::Tab(3), Hot::Tab(0), Hot::Mirror] {
            assert_eq!(Hot::from_code(hot.code()), hot);
        }
    }

    /// Sur la capture du jeu, en 1 521 × 980 : l'ovale va de 385 à 848, l'écran de 930 à 1 205.
    #[test]
    fn the_device_is_framed_like_the_game() {
        let frame = Frame::new(1521.0, 980.0);
        let mirror = frame.rect(Frame::MIRROR.0, Frame::MIRROR.1, 1.7);
        assert!((mirror.x - 385.0).abs() < 25.0 && (mirror.x + mirror.width - 848.0).abs() < 25.0, "{mirror:?}");
        let ([left, _], scale) = frame.panel();
        let (from, to) = (left + 930.0 * scale, left + 1270.0 * scale);
        assert!((from - 930.0).abs() < 20.0 && (to - 1215.0).abs() < 20.0, "{from} {to}");
        let narrow = Frame::new(1280.0, 1024.0);
        assert!(narrow.field() > frame.field(), "on recule sur un écran étroit");
    }
}
