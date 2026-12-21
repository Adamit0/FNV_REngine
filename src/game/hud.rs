//! Le HUD d'origine, celui de `menus\main\hud_main_menu.xml`.
//!
//! Le fichier ne décrit presque rien par lui-même : il déclare des cadres vides (`HitPoints`,
//! `ActionPoints`, `ReticleCenter`, `Info`, `Messages`...) et, dans `hudtemplates.xml`, les
//! modèles de ce qu'on y met — les crochets lumineux, la jauge à graduations, la fenêtre de la
//! boussole, le réticule. C'est le code du jeu qui place les cadres et y crée les modèles ; ce
//! module fait ce travail-là, et laisse tout le dessin au XML.
//!
//! Les positions des cadres sont donc la seule chose écrite ici. Elles suivent les images
//! elles-mêmes : le crochet gauche (`glow_hud_left_seperatorglow.dds`, 512 x 256) trace sa ligne
//! horizontale à 68 pixels de son bord haut, et le modèle de la boussole se pose à `y = 65` —
//! la jauge des points de vie va donc au-dessus de la ligne, la boussole en dessous, exactement
//! comme dans le jeu.

mod compass;
use compass::Compass;
pub use compass::Landmarks;

use crate::formats::esm::EsmContents;

use super::talk::{DialogView, MessageView};
use super::tile::{TileId, Tiles};

mod reminder;
pub use reminder::Reminders;
use reminder::{Panel, Reminder};

/// Ce que l'invite d'activation affiche sous le réticule.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    /// Le verbe : « Prendre », « Ouvrir ».
    pub verb: String,
    pub name: String,
    pub count: i32,
    /// Poids et valeur, pour un objet qu'on peut emporter.
    pub stats: Option<(f32, i32)>,
}

/// Un message en haut à gauche : quête mise à jour, objet ramassé.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub text: String,
    /// Le fondu, de 0 à 1.
    pub alpha: f32,
}

/// Les conseils d'un script attendent leur tour derrière les messages immédiats.
/// Le compteur ne tourne que pendant les images où le conseil peut se lire.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Notices(std::collections::VecDeque<(String, f32)>);

impl Notices {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Une sauvegarde modifiée ne doit pas pouvoir bloquer la file.
    pub fn restored(mut self) -> Self {
        self.0.retain(|(line, left)| !line.trim().is_empty() && *left > 0.0 && *left <= 14.0);
        self.0.truncate(8);
        self
    }

    pub fn push(&mut self, text: String) {
        if text.trim().is_empty() || self.0.iter().any(|(line, _)| *line == text) {
            return;
        }
        // Un script peut écrire à chaque image. Garder le conseil en cours et
        // les sept plus récents, le journal de la console garde le reste.
        if self.0.len() == 8 {
            self.0.remove(1);
        }
        let seconds = (text.chars().count() as f32 / 18.0 + 1.0).clamp(4.0, 14.0);
        self.0.push_back((text, seconds));
    }

    pub fn advance(&mut self, dt: f32) {
        if let Some((_, left)) = self.0.front_mut() {
            *left -= dt;
            if *left <= 0.0 {
                self.0.pop_front();
            }
        }
    }

    pub fn current(&self) -> Option<Message> {
        let (text, left) = self.0.front()?;
        Some(Message { text: text.clone(), alpha: left.min(1.0) })
    }
}

/// L'état du jeu que le HUD montre.
#[derive(Debug, Clone, Default)]
pub struct HudState {
    pub landmarks: Landmarks,
    pub prompt: Option<Prompt>,
    /// Valeur courante et maximale.
    pub health: [f32; 2],
    pub action_points: [f32; 2],
    /// Cap du regard, en degrés dans le sens des aiguilles d'une montre depuis le nord.
    pub heading: f32,
    pub message: Option<Message>,
    pub reminder: Option<Reminder>,
    /// La phrase d'un `SayTo`, en sous-titre.
    pub subtitle: Option<String>,
    /// Le menu de dialogue, quand une conversation est ouverte.
    pub dialog: Option<DialogView>,
    /// Une boîte à boutons ouverte par un script.
    pub message_box: Option<MessageView>,
    /// Le nom en cours de saisie, quand le jeu le demande.
    pub name_entry: Option<String>,
    /// Une machine occupe l'écran — le testeur de VIGUEUR. Le jeu retire alors tout le HUD :
    /// c'est elle, le menu.
    pub machine: bool,
    /// L'écran des compétences marquées ou celui des traits, quand la quête l'ouvre.
    pub choice: Option<(super::chargen::Chooser, super::chargen::ChoiceView)>,
    /// Le Reflectron, quand la quête l'ouvre.
    pub reflectron: Option<super::reflectron::ReflectronView>,
    /// Les munitions de l'arme en main, « chargeur/réserve ».
    pub ammo: Option<String>,
}

/// Une jauge : son libellé et sa rangée de graduations.
struct Gauge {
    rect: TileId,
    meter: Option<TileId>,
    /// Largeur de la jauge pleine (`_TotalWidth` du modèle).
    total: f32,
}

pub struct Hud {
    pub root: TileId,
    health: Option<Gauge>,
    action_points: Option<Gauge>,
    /// Le compteur de munitions, sous la ligne du crochet des points d'action.
    ammo: Option<TileId>,
    compass: Option<Compass>,
    reticle_rect: Option<TileId>,
    reticle: Option<TileId>,
    info: Option<Info>,
    messages: Option<Messages>,
    reminder: Option<Panel>,
    subtitles: Option<(TileId, Option<TileId>)>,
}

struct Info {
    rect: TileId,
    name: Option<TileId>,
    separator: Option<TileId>,
    weight: Option<TileId>,
    value: Option<TileId>,
    button: Option<TileId>,
    weight_label: String,
    value_label: String,
}

struct Messages {
    rect: TileId,
    bracket: Option<TileId>,
    icon: Option<TileId>,
    text: Option<TileId>,
}

/// Largeur des cadres de jauge, déclarée par `hud_main_menu.xml`.
const HIT_POINTS_WIDTH: f32 = 369.0;
const ACTION_POINTS_WIDTH: f32 = 386.0;
/// Hauteur du compteur de munitions dans le cadre des points d'action : sous la ligne du
/// crochet, qu'il trace à 68 pixels de son bord haut, là où la boussole se pose de l'autre côté.
const AMMO_Y: f32 = 70.0;
/// Hauteur commune des deux cadres du bas.
const GAUGE_HEIGHT: f32 = 127.0;
/// La place du réticule dans le cadre `ReticleCenter` (`template_reticle_center`).
const RETICLE_IMAGE: [f32; 4] = [2.0, 9.0, 64.0, 64.0];
const INFO_WIDTH: f32 = 320.0;
/// Largeur du cadre des sous-titres, déclarée par `hud_main_menu.xml`.
const SUBTITLE_WIDTH: f32 = 800.0;
/// Écart entre le centre de l'écran et le haut de l'invite.
const INFO_DROP: f32 = 44.0;
/// Les graduations font 8 pixels : une jauge n'en montre que des entières.
const TICK_WIDTH: f32 = 8.0;

/// Les blocs du HUD que le moteur laisse cachés : voir [`Hud::build`].
const HIDDEN: [&str; 15] = [
    "SneakMeter",
    "EnemyHealth",
    "Hokeys",
    "Region_Location",
    "XPMeter",
    "RadiationMeter",
    "Explosive_positioning_rect",
    "crippled_limb_indicator",
    "DDTIcon",
    "DDTIconAP",
    "DDTIconEnemy",
    "DDTIconEnemyAP",
    "AmmoTypeLabel",
    "HardcoreMode",
    "CNDArrows",
];

impl Hud {
    /// Charge l'écran et crée, à partir de ses modèles, tout ce que le code du jeu y crée.
    pub fn build(tiles: &mut Tiles, esm: &EsmContents) -> Option<Hud> {
        let root = tiles.load_menu("hud_main_menu.xml")?;
        // Les cadres que le code place sur l'écran. Le fichier ne leur donne que leur taille :
        // sans `locus`, ce qu'on y crée se positionnerait depuis le coin du menu, et tout le HUD
        // s'empilerait en haut à gauche.
        for name in ["HitPoints", "ActionPoints", "ReticleCenter", "Info", "Messages"] {
            if let Some(rect) = tiles.find(root, name) {
                tiles.set(rect, "locus", true);
            }
        }
        // Ce que le code du jeu ne montre qu'à l'occasion — irradiation, besoins du mode
        // Hardcore, membres estropiés, gain d'expérience, discrétion, santé de l'ennemi visé,
        // lieu découvert — et que le moteur ne simule pas encore. Laissés à leurs valeurs par
        // défaut, ces blocs s'empileraient dans le coin du menu.
        for name in HIDDEN {
            if let Some(tile) = tiles.find(root, name) {
                tiles.set(tile, "visible", false);
            }
        }

        let health = tiles.find(root, "HitPoints").map(|rect| {
            Self::gauge(tiles, rect, "template_left_bracket", esm.text("sStatsHP", "PV"), false)
        });
        let action_points = tiles.find(root, "ActionPoints").map(|rect| {
            Self::gauge(tiles, rect, "template_right_bracket", esm.text("sStatsAP", "PA"), true)
        });

        // Les munitions sous la ligne du crochet des points d'action, en miroir de la boussole
        // sous celle des points de vie : un texte du jeu, aligné à droite sur le libellé « PA ».
        let ammo = action_points.as_ref().and_then(|g| tiles.instantiate(g.rect, "template_justify_right_text"));
        if let Some(ammo) = ammo {
            tiles.set(ammo, "x", ACTION_POINTS_WIDTH - 26.0);
            tiles.set(ammo, "y", AMMO_Y);
            tiles.set(ammo, "alpha", 255.0);
        }

        // La boussole se loge sous la ligne du crochet des points de vie. La bande fait le tour
        // complet de l'horizon : elle doit boucler, d'où la répétition.
        let compass = health.as_ref().and_then(|g| Compass::build(tiles, g.rect));

        let reticle_rect = tiles.find(root, "ReticleCenter");
        let reticle = reticle_rect.and_then(|r| tiles.instantiate(r, "template_reticle_center"));

        let info = tiles.find(root, "Info").map(|rect| {
            let text = |tiles: &mut Tiles, template: &str| {
                let id = tiles.instantiate(rect, template)?;
                tiles.set(id, "alpha", 255.0);
                Some(id)
            };
            let name = text(tiles, "template_justify_center_text");
            let separator = tiles.instantiate(rect, "template_info_seperator");
            let weight = text(tiles, "template_justify_right_text");
            let value = text(tiles, "template_justify_left_text");
            let button = tiles.find(rect, "justify_center_hotrect");
            if let Some(button) = button {
                tiles.set(button, "_PCButtonText", "E)");
            }
            Info {
                rect,
                name,
                separator,
                weight,
                value,
                button,
                weight_label: esm.text("sInventoryWeight", "PDS").to_string(),
                value_label: esm.text("sInventoryValue", "VAL").to_string(),
            }
        });

        let messages = tiles.find(root, "Messages").map(|rect| {
            let bracket = tiles.instantiate(rect, "template_message_bracket");
            let icon = tiles.instantiate(rect, "template_message_icon");
            let text = tiles.instantiate(rect, "template_justify_left_text");
            if let Some(text) = text {
                tiles.set(text, "x", 140.0);
                tiles.set(text, "y", 24.0);
                tiles.set(text, "wrapwidth", 300.0);
            }
            Messages { rect, bracket, icon, text }
        });

        // Les sous-titres : un cadre de 800 sur 110 que le fichier laisse vide, où le code pose un
        // texte centré. Le jeu les place au-dessus des jauges, au milieu.
        let subtitles = tiles.find(root, "Subtitles").map(|rect| {
            tiles.set(rect, "locus", true);
            let text = tiles.instantiate(rect, "template_justify_center_text");
            if let Some(text) = text {
                tiles.set(text, "x", SUBTITLE_WIDTH * 0.5);
                tiles.set(text, "wrapwidth", SUBTITLE_WIDTH - 40.0);
                tiles.set(text, "alpha", 255.0);
            }
            (rect, text)
        });

        let reminder = Panel::build(tiles, root);
        Some(Hud { root, health, action_points, ammo, compass, reticle_rect, reticle, info, messages, reminder, subtitles })
    }

    fn gauge(tiles: &mut Tiles, rect: TileId, bracket: &str, label: &str, right: bool) -> Gauge {
        tiles.instantiate(rect, bracket);
        let width = if right { ACTION_POINTS_WIDTH } else { HIT_POINTS_WIDTH };
        // Le libellé à l'extérieur, la jauge vers l'intérieur : « PV ||||| » à gauche,
        // « ||||| PA » à droite.
        let template = if right { "template_justify_right_text" } else { "template_justify_left_text" };
        if let Some(text) = tiles.instantiate(rect, template) {
            tiles.set(text, "string", label);
            tiles.set(text, "visible", true);
            tiles.set(text, "alpha", 255.0);
            tiles.set(text, "x", if right { width - 26.0 } else { 18.0 });
            tiles.set(text, "y", 28.0);
        }
        let meter = tiles.instantiate(rect, "template_meter");
        let total = meter.map_or(300.0, |m| tiles.num(m, "_TotalWidth").max(TICK_WIDTH));
        if let Some(meter) = meter {
            tiles.set(meter, "y", 38.0);
            tiles.set(meter, "visible", true);
        }
        Gauge { rect, meter, total: total.min(width - 80.0) }
    }

    /// Recopie l'état du jeu dans les tuiles, et place les cadres sur l'écran.
    pub fn update(&self, tiles: &mut Tiles, state: &HudState) {
        // Le menu naît caché (`<visible>&false;</visible>`) : c'est le code qui le montre, quand
        // le jeu reprend la main.
        tiles.set(self.root, "visible", true);
        let screen = tiles.screen();
        // La marge du jeu : deux fois la zone de sécurité, comme `_x_buffer` dans les menus.
        let margin = [screen.crop[0] * 2.0, screen.crop[1] * 2.0];
        let bottom = screen.height - margin[1] - GAUGE_HEIGHT;

        if let Some(gauge) = &self.health {
            tiles.set(gauge.rect, "x", margin[0]);
            tiles.set(gauge.rect, "y", bottom);
            Self::fill(tiles, gauge, state.health, 50.0, false);
        }
        if let Some(gauge) = &self.action_points {
            tiles.set(gauge.rect, "x", screen.width - margin[0] - ACTION_POINTS_WIDTH);
            tiles.set(gauge.rect, "y", bottom);
            Self::fill(tiles, gauge, state.action_points, ACTION_POINTS_WIDTH - 56.0, true);
        }

        if let Some(ammo) = self.ammo {
            tiles.set(ammo, "visible", state.ammo.is_some());
            tiles.set(ammo, "string", state.ammo.clone().unwrap_or_default());
        }

        if let Some(compass) = &self.compass {
            compass.update(tiles, state.heading, &state.landmarks);
        }

        if let Some(rect) = self.reticle_rect {
            let image_centre = [RETICLE_IMAGE[0] + RETICLE_IMAGE[2] * 0.5, RETICLE_IMAGE[1] + RETICLE_IMAGE[3] * 0.5];
            tiles.set(rect, "x", screen.width * 0.5 - image_centre[0]);
            tiles.set(rect, "y", screen.height * 0.5 - image_centre[1]);
        }
        if let Some(reticle) = self.reticle {
            // Le réticule se remplit quand il désigne quelque chose : ses deux images sont
            // rangées par le modèle dans `user0` et `user1`.
            let which = if state.prompt.is_some() { "user1" } else { "user0" };
            let file = tiles.get(reticle, which);
            tiles.set(reticle, "filename", file);
        }

        if let Some(info) = &self.info {
            self.update_info(tiles, info, state.prompt.as_ref(), screen.width, screen.height);
        }
        if let Some(messages) = &self.messages {
            Self::update_messages(tiles, messages, state.message.as_ref(), margin);
        }
        if let Some(panel) = &self.reminder {
            panel.update(tiles, state.reminder.as_ref(), margin);
        }
        if let Some((rect, text)) = self.subtitles {
            tiles.set(rect, "x", (screen.width - SUBTITLE_WIDTH) * 0.5);
            tiles.set(rect, "y", bottom - 60.0);
            tiles.set(rect, "visible", state.subtitle.is_some());
            if let Some(text) = text {
                tiles.set(text, "visible", state.subtitle.is_some());
                tiles.set(text, "string", state.subtitle.clone().unwrap_or_default());
            }
        }
    }

    fn fill(tiles: &mut Tiles, gauge: &Gauge, [current, maximum]: [f32; 2], anchor: f32, right: bool) {
        let Some(meter) = gauge.meter else { return };
        let fraction = if maximum > 0.0 { (current / maximum).clamp(0.0, 1.0) } else { 0.0 };
        let width = (fraction * gauge.total / TICK_WIDTH).round() * TICK_WIDTH;
        // À droite, la jauge se vide vers son libellé : son bord droit reste fixe.
        let x = if right { anchor - width } else { anchor };
        tiles.set(meter, "x", x);
        tiles.set(meter, "width", width);
        tiles.set(meter, "visible", width > 0.0);
    }

    fn update_info(&self, tiles: &mut Tiles, info: &Info, prompt: Option<&Prompt>, width: f32, height: f32) {
        tiles.set(info.rect, "x", (width - INFO_WIDTH) * 0.5);
        tiles.set(info.rect, "y", height * 0.5 + INFO_DROP);
        let visible = prompt.is_some();
        for tile in [info.name, info.separator, info.weight, info.value, info.button].into_iter().flatten() {
            tiles.set(tile, "visible", visible);
        }
        let Some(prompt) = prompt else { return };

        let centre = INFO_WIDTH * 0.5;
        let mut y = 0.0;
        if let Some(name) = info.name {
            let label = match prompt.count > 1 {
                true => format!("{} ({})", prompt.name, prompt.count),
                false => prompt.name.clone(),
            };
            tiles.set(name, "string", label);
            tiles.set(name, "x", centre);
            tiles.set(name, "y", y);
            tiles.set(name, "visible", !prompt.name.is_empty());
            if !prompt.name.is_empty() {
                y += tiles.num(name, "height");
            }
        }

        // Le poids et la valeur de part et d'autre de la barre du séparateur.
        let stats = prompt.stats;
        if let Some(separator) = info.separator {
            tiles.set(separator, "visible", stats.is_some());
            tiles.set(separator, "y", y - 4.0);
        }
        if let Some((weight, value)) = stats {
            if let Some(tile) = info.weight {
                tiles.set(tile, "string", format!("{} {}", info.weight_label, format_weight(weight)));
                tiles.set(tile, "x", centre - 14.0);
                tiles.set(tile, "y", y + 10.0);
            }
            if let Some(tile) = info.value {
                tiles.set(tile, "string", format!("{} {}", info.value_label, value));
                tiles.set(tile, "x", centre + 10.0);
                tiles.set(tile, "y", y + 10.0);
            }
            y += 46.0;
        } else {
            for tile in [info.weight, info.value].into_iter().flatten() {
                tiles.set(tile, "visible", false);
            }
        }

        if let Some(button) = info.button {
            tiles.set(button, "string", prompt.verb.as_str());
            tiles.set(button, "_x", centre);
            tiles.set(button, "_y", y);
        }
    }

    fn update_messages(tiles: &mut Tiles, messages: &Messages, message: Option<&Message>, margin: [f32; 2]) {
        tiles.set(messages.rect, "x", margin[0]);
        tiles.set(messages.rect, "y", margin[1] + 20.0);
        let alpha = message.map_or(0.0, |m| m.alpha.clamp(0.0, 1.0) * 255.0);
        for tile in [messages.bracket, messages.icon, messages.text].into_iter().flatten() {
            tiles.set(tile, "alpha", alpha);
            tiles.set(tile, "visible", message.is_some());
        }
        if let (Some(text), Some(message)) = (messages.text, message) {
            tiles.set(text, "string", message.text.as_str());
        }
    }
}

/// Un poids comme le jeu l'affiche en français : une décimale au plus, et une virgule.
fn format_weight(weight: f32) -> String {
    let rounded = (weight * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded:.1}").replace('.', ",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_use_a_french_comma() {
        assert_eq!(format_weight(1.0), "1");
        assert_eq!(format_weight(1.5), "1,5");
        assert_eq!(format_weight(0.25), "0,3");
    }

    #[test]
    fn notices_keep_the_visible_line_and_fade_one_at_a_time() {
        let mut hints = Notices::default();
        hints.push("   ".into());
        hints.push("Premier".into());
        hints.advance(3.5);
        hints.push("Premier".into());
        for n in 1..=8 {
            hints.push(n.to_string());
        }
        assert_eq!(hints.current().unwrap(), Message { text: "Premier".into(), alpha: 0.5 });
        hints.advance(0.5);
        assert_eq!(hints.current().unwrap().text, "2");
        hints.advance(4.0);
        assert_eq!(hints.current().unwrap().text, "3");
    }

    #[test]
    fn longer_notices_have_time_to_be_read() {
        let mut hints = Notices::default();
        hints.push("é".repeat(90));
        hints.advance(4.0);
        assert_eq!(hints.current().unwrap().alpha, 1.0);
        hints.advance(2.0);
        assert!(hints.current().is_none());
    }

    #[test]
    fn a_stale_notice_cannot_hold_up_the_next_one_on_load() {
        let data = r#"[["bloqué",36000],["fini",0],[" ",2],["suite",0.25]]"#;
        let mut hints = serde_json::from_str::<Notices>(data).unwrap().restored();
        assert_eq!(hints.current().unwrap(), Message { text: "suite".into(), alpha: 0.25 });
        hints.advance(0.25);
        assert!(hints.is_empty());
    }
}
