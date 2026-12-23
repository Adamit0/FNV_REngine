//! Ce qu'on peut toucher : viser un objet, lire son nom, appuyer sur E.
//!
//! C'est la tâche qui rend visibles les 526 blocs `OnActivate` du jeu. Jusqu'ici le moteur
//! affichait la Mojave ; à partir d'ici on peut s'en servir. Trois choses la composent :
//!
//! 1. **Viser.** Parmi les objets à portée, lequel est sous le réticule.
//! 2. **Nommer.** Le `FULL` de l'objet, traduit, et non son nom de code : « Porte » et non
//!    `GSSaloonDoor01`. Une référence peut porter le sien, qui l'emporte — 761 placements du jeu
//!    sont ainsi renommés à la main.
//! 3. **Ouvrir.** Une porte porte un `XTEL` : la porte d'en face, et le seuil devant elle. 1 108
//!    références du jeu en ont un.
//!
//! **La visée est une sphère, pas un rayon sur la géométrie.** On teste le rayon du regard contre
//! la sphère englobante de chaque objet proche, ce qui laisse théoriquement viser une poignée à
//! travers une cloison. À la portée où la question se pose — `fMaxActivateDist`, moins de deux
//! mètres — il faudrait une cloison plus fine que le bras du personnage pour que ça se remarque.

use std::collections::HashMap;

use crate::formats::esm::{self, CELL_SIZE};
use crate::formats::nif::NifTransform;

/// Rotation du seuil XTEL en radians, puis lacet et tangage de la caméra en degrés.
/// Comme dans une sauvegarde du jeu, le cap part du nord vers l'est. La caméra
/// part de l'est vers le nord et son tangage positif regarde vers le haut.
pub fn arrival_angles([x, _, z]: [f32; 3]) -> (f32, f32) {
    (90.0 - z.to_degrees(), -x.to_degrees())
}

/// Côté des cases de la grille de recherche, en unités du jeu.
///
/// Le même quart de cellule que la grille des collisions, et pour la même raison : assez fin pour
/// qu'une case de désert vide ne contienne rien, assez large pour qu'on n'en visite jamais plus
/// de quatre à la portée d'un bras.
const GRID_STEP: f32 = CELL_SIZE / 4.0;

/// Rayon de la sphère qu'on vise autour d'un objet, en unités.
///
/// Un peu plus d'un mètre pour couvrir une porte. Autour d'un bureau cette sphère peut aussi
/// recouvrir son terminal, qu'on départage alors en visant l'écran.
const PICK_RADIUS: f32 = 72.0;

/// De combien remonter le centre de cette sphère au-dessus de l'origine de la référence.
///
/// Les références du jeu ont leur origine **au pied** de l'objet. Une sphère centrée là s'étend du
/// sol à un mètre de haut — sous les yeux du personnage, qui sont à 1,70 m : pour ouvrir une porte
/// il fallait littéralement regarder par terre devant elle. En la remontant de son propre rayon,
/// elle couvre du sol à deux mètres, soit exactement la hauteur utile d'une porte, et le regard
/// horizontal la rencontre.
const PICK_LIFT: f32 = PICK_RADIUS;

/// Rayon de la sphère qu'on vise autour d'un objet **portable**, en unités : une vingtaine de
/// centimètres.
///
/// La sphère d'une porte couvre une étagère entière. Pour ouvrir quelque chose, ça ne gêne pas ;
/// pour choisir une bouteille parmi cinq, si : c'était toujours la plus proche de l'œil qu'on
/// prenait, quelle que soit celle qu'on visait. Un objet qui se tient dans la main se vise donc
/// à sa taille, et sur lui-même — sans être remonté à hauteur d'homme, puisqu'il est posé là où
/// on le voit.
const SMALL_PICK_RADIUS: f32 = 14.0;

/// Le modèle courant de terminal de bureau mesure 42 × 40 × 37 unités (`OBND`).
/// Viser au centre de l'écran laisse le meuble juste dessous accessible.
const SCREEN_LIFT: f32 = 20.0;
const SCREEN_RADIUS: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ResidentAction {
    Talk,
    Activate,
    /// Fouiller un corps.
    Search,
}

/// Seule la conversation commencée par le joueur dépend du drapeau ACBS.
pub(crate) fn resident_action(machine: &crate::game::script::Machine, form: u32) -> Option<ResidentAction> {
    // On ne parle pas à qui se bat contre nous.
    if machine.combat_target(form) == Some(machine.player_form()) {
        return None;
    }
    // Un inconscient ne répond pas, mais son script peut avoir quelque chose à proposer : le terminal
    // d'un robot, les pansements d'un blessé.
    if machine.limp(form).is_some() {
        return Some(ResidentAction::Activate);
    }
    if machine.facts_of(form).is_none_or(|actor| actor.can_talk) {
        Some(ResidentAction::Talk)
    } else {
        machine.has_activation_handler(form).then_some(ResidentAction::Activate)
    }
}

/// Portée de repli si le plugin ne dit rien, en unités.
const DEFAULT_REACH: f32 = 152.0;

/// Une porte large, qu'on vise sur toute sa surface : sa boîte dans le repère du modèle, et sa pose.
#[derive(Debug, Clone, Copy)]
pub struct Leaf {
    pub placed: NifTransform,
    pub low: [f32; 3],
    pub high: [f32; 3],
}

impl Leaf {
    /// Une sphère qui la contient, pour la ranger dans la grille.
    fn sphere(&self) -> ([f32; 3], f32) {
        let centre = std::array::from_fn(|k| (self.low[k] + self.high[k]) * 0.5);
        let half: f32 = (0..3).map(|k| (self.high[k] - self.low[k]).powi(2)).sum::<f32>().sqrt() * 0.5;
        (self.placed.apply_point(centre), half * self.placed.scale)
    }

    /// Ce point est-il dedans, à `slack` unités près ?
    fn holds(&self, point: [f32; 3], slack: f32) -> bool {
        let local = self.placed.inverse().apply_point(point);
        let slack = slack / self.placed.scale.abs().max(1e-3);
        (0..3).all(|k| (self.low[k] - slack..=self.high[k] + slack).contains(&local[k]))
    }

    /// Distance à laquelle le rayon entre dans la boîte, comme [`ray_hits_sphere`].
    fn hit(&self, origin: [f32; 3], direction: [f32; 3]) -> Option<f32> {
        let back = self.placed.inverse();
        let from = back.apply_point(origin);
        let to = back.apply_point(std::array::from_fn(|k| origin[k] + direction[k]));
        // Le pas local vaut une unité du monde : la distance trouvée se lit donc telle quelle.
        let (mut enter, mut leave) = (0.0f32, f32::INFINITY);
        for k in 0..3 {
            let step = to[k] - from[k];
            if step.abs() < 1e-6 {
                if !(self.low[k]..=self.high[k]).contains(&from[k]) {
                    return None;
                }
                continue;
            }
            let (a, b) = ((self.low[k] - from[k]) / step, (self.high[k] - from[k]) / step);
            (enter, leave) = (enter.max(a.min(b)), leave.min(a.max(b)));
        }
        (enter <= leave).then_some(enter)
    }
}

/// Un objet du monde qu'on peut activer.
#[derive(Debug, Clone)]
pub struct Activatable {
    pub form: u32,
    pub position: [f32; 3],
    /// Le milieu de ce qu'on regarde, quand on le connaît mieux que par `position` : celui d'une
    /// porte, dont l'origine est souvent sur ses gonds.
    pub centre: Option<[f32; 3]>,
    /// Sa boîte, si c'est une porte trop large pour une sphère.
    pub leaf: Option<Leaf>,
    /// Le nom que le joueur doit lire, déjà traduit. Vide si l'objet n'en porte pas.
    pub name: String,
    /// La signature de l'objet de base : `DOOR`, `ACTI`, `CONT`, `TERM`.
    pub kind: [u8; 4],
    /// Où mène cet objet, s'il mène quelque part.
    pub teleport: Option<esm::Teleport>,
    /// Le son que fait l'objet quand on l'ouvre (`ANAM` du record de base), ou 0.
    pub open_sound: u32,
    /// Le son qu'il fait en se refermant, ou 0.
    pub close_sound: u32,
    /// Le verbe que le plugin lui donne en propre (`XATO`) : « Cueillir la fleur de broc ».
    pub verb: Option<String>,
    /// L'objet de base, s'il se ramasse : ce qui entre dans le sac. 0 pour le reste du décor.
    pub item: u32,
    /// Combien d'exemplaires on ramasse d'un coup (`XCNT` de la référence).
    pub count: i32,
}

impl Activatable {
    pub fn is_door(&self) -> bool {
        &self.kind == b"DOOR"
    }

    pub fn is_portable(&self) -> bool {
        self.item != 0
    }

    /// Le meuble doit être sous le terminal et assez proche pour porter l'écran. Une boîte à outils
    /// posée à côté de lui, sur la même table, ne le cache pas davantage.
    fn above_desk(&self, desk: &Self) -> bool {
        let [x, y, z] = self.position;
        let [a, b, c] = desk.position;
        matches!(&desk.kind, b"FURN" | b"CONT")
            && (-SCREEN_LIFT..=PICK_LIFT).contains(&(z - c))
            && (x - a).hypot(y - b) <= PICK_RADIUS
    }

    /// La sphère qu'on vise : son centre et son rayon.
    fn sphere(&self) -> ([f32; 3], f32) {
        if let Some(leaf) = &self.leaf {
            return leaf.sphere();
        }
        if let Some(centre) = self.centre {
            return (centre, PICK_RADIUS);
        }
        match self.is_portable() {
            true => (self.position, SMALL_PICK_RADIUS),
            false => (aim_point(self.position), PICK_RADIUS),
        }
    }
}

/// Ce que le joueur a sous son réticule.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub form: u32,
    /// L'invite complète, pour la console et le journal : « Ouvrir Porte ».
    pub prompt: String,
    /// Ses morceaux, que le HUD place chacun à sa ligne : le verbe sur le bouton, le nom
    /// au-dessus, le nombre à côté du nom.
    pub verb: String,
    pub name: String,
    pub count: i32,
    /// L'objet de base qui entrerait dans le sac, ou 0 : le HUD en affiche le poids et la valeur.
    pub item: u32,
    pub distance: f32,
    /// S'en servir serait un crime : l'invite passe à la couleur d'alerte du HUD.
    pub crime: bool,
}

/// Le centre de visée suit le corps. La référence conserve la position du plugin, qui sert
/// encore à retirer l'instance du monde et à restaurer une sauvegarde.
struct Entry {
    item: Activatable,
    centre: [f32; 3],
    radius: f32,
    body: Option<u32>,
}

/// Les objets activables de la zone chargée, rangés pour être retrouvés vite.
#[derive(Default)]
pub struct Reachables {
    items: Vec<Entry>,
    /// Case de la grille -> rangs des objets qui s'y trouvent.
    grid: HashMap<(i32, i32), Vec<u32>>,
    by_form: HashMap<u32, u32>,
    by_body: HashMap<u32, u32>,
    /// Portée du bras, lue dans les `GMST` du plugin.
    reach: f32,
    /// Libellés du plugin, pour composer l'invite dans la langue de l'installation.
    verb_open: String,
    verb_use: String,
    verb_take: String,
}

impl Reachables {
    /// Prépare la table à partir des réglages du plugin.
    pub fn new(esm: &esm::EsmContents) -> Reachables {
        Reachables {
            reach: esm.setting("fMaxActivateDist", DEFAULT_REACH),
            // Le jeu porte ses propres verbes, déjà traduits : les lire plutôt que les réécrire,
            // c'est obtenir gratuitement la bonne langue.
            verb_open: esm.text("sOpen", "Ouvrir").to_string(),
            verb_use: esm.text("sActivate", "Activer").to_string(),
            verb_take: esm.text("sTargetTypeTake", "Prendre").to_string(),
            ..Default::default()
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn get(&self, form: u32) -> Option<&Activatable> {
        self.by_form.get(&form).map(|&i| &self.items[i as usize].item)
    }

    /// Ajoute un objet activable.
    pub fn add(&mut self, item: Activatable) {
        let index = self.items.len() as u32;
        self.by_form.insert(item.form, index);
        let (centre, radius) = item.sphere();
        self.items.push(Entry { item, centre, radius, body: None });
        self.insert_in_grid(index, centre, radius);
    }

    fn insert_in_grid(&mut self, index: u32, centre: [f32; 3], radius: f32) {
        let (lo, hi) = span(centre, radius);
        for gx in lo.0..=hi.0 {
            for gy in lo.1..=hi.1 {
                // Conserver l'ordre de chargement en cas de cibles à égale distance.
                let cell = self.grid.entry((gx, gy)).or_default();
                let slot = cell.partition_point(|&i| i < index);
                cell.insert(slot, index);
            }
        }
    }

    pub fn bind_body(&mut self, body: u32, form: u32) {
        if let Some(&index) = self.by_form.get(&form) {
            if let Some(old) = self.body_of(form) {
                self.by_body.remove(&old);
            }
            if let Some(old) = self.by_body.insert(body, index) {
                self.items[old as usize].body = None;
            }
            self.items[index as usize].body = Some(body);
        }
    }

    /// Le tir connaît la référence, la physique attend le numéro du corps.
    pub fn body_of(&self, form: u32) -> Option<u32> {
        self.items[*self.by_form.get(&form)? as usize].body
    }

    /// Et la physique, qui trouve un corps sur le chemin d'une balle, veut savoir ce que c'est.
    pub fn form_of(&self, body: u32) -> Option<u32> {
        self.by_body.get(&body).map(|&index| self.items[index as usize].item.form)
    }

    /// Seuls les objets qui franchissent un bord de case demandent de retoucher la grille.
    pub fn move_body(&mut self, body: u32, centre: [f32; 3]) {
        let Some(&index) = self.by_body.get(&body) else { return };
        let entry = &mut self.items[index as usize];
        let radius = entry.radius;
        let (lo, hi) = span(entry.centre, radius);
        entry.centre = centre;
        if (lo, hi) == span(centre, radius) {
            return;
        }
        for gx in lo.0..=hi.0 {
            for gy in lo.1..=hi.1 {
                let Some(cell) = self.grid.get_mut(&(gx, gy)) else { continue };
                cell.retain(|&i| i != index);
                if cell.is_empty() {
                    self.grid.remove(&(gx, gy));
                }
            }
        }
        self.insert_in_grid(index, centre, radius);
    }

    /// Ce que le regard rencontre en premier, s'il rencontre quelque chose.
    ///
    /// `forward` doit être unitaire. Rend l'objet **le plus proche le long du rayon**, et non le
    /// mieux aligné. Seule exception : l'écran visé au-dessus d'un meuble.
    pub fn aim(&self, eye: [f32; 3], forward: [f32; 3], hidden: &dyn Fn(u32) -> bool) -> Option<Target> {
        let (distance, item) = self.first_along(eye, forward, self.reach, hidden, true)?;
        Some(self.target(item, distance))
    }

    /// Jusqu'où le joueur peut tendre la main.
    pub fn reach(&self) -> f32 {
        self.reach
    }

    pub fn target(&self, item: &Activatable, distance: f32) -> Target {
        Target {
            form: item.form,
            prompt: self.prompt_for(item),
            verb: self.verb_for(item).to_string(),
            name: item.name.clone(),
            count: item.count,
            item: item.item,
            distance,
            crime: false,
        }
    }

    /// Ce qu'une balle rencontre le long du rayon, avant le décor qui l'arrête à `range` : sa
    /// référence et sa distance.
    ///
    /// Les sphères qu'on vise à la main ne conviennent pas : celle d'un tabouret fait 72 unités, et le
    /// joueur accoudé au comptoir du Prospector Saloon était dedans. Toutes ses balles s'arrêtaient au
    /// bout du canon. Un objet fixe se touche donc là où sa coque a arrêté la balle, et l'on ne fait
    /// que lui donner un nom ; un objet libre se touche par la physique, qui connaît sa boîte.
    pub fn shoot(&self, eye: [f32; 3], forward: [f32; 3], range: f32, hidden: &dyn Fn(u32) -> bool) -> Option<(u32, f32)> {
        let end: [f32; 3] = std::array::from_fn(|k| eye[k] + forward[k] * range);
        let named = |item: &Activatable| matches!(&item.kind, b"DOOR" | b"ACTI" | b"TERM");
        let fixed = self
            .grid
            .get(&span(end, 0.0).0)
            .into_iter()
            .flatten()
            .map(|&index| &self.items[index as usize])
            .filter(|entry| entry.body.is_none() && named(&entry.item) && !hidden(entry.item.form))
            .filter_map(|entry| {
                // L'objet se dresse de son origine jusqu'à deux fois la hauteur de son centre.
                let (foot, middle) = (entry.item.position[2], entry.centre[2]);
                let z = end[2].clamp(foot.min(middle), foot.max(2.0 * middle - foot));
                let far = (entry.centre[0] - end[0]).hypot(entry.centre[1] - end[1]).hypot(z - end[2]);
                let reached = match &entry.item.leaf {
                    Some(leaf) => leaf.holds(end, 10.0),
                    None => far <= entry.radius * 0.6,
                };
                reached.then_some((far, entry.item.form))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, form)| (form, range));
        // Un objet qu'on ramasse, mais que la physique ne connaît pas : sa petite sphère suffit.
        let loose = |form: u32| hidden(form) || self.body_of(form).is_some() || !self.get(form).is_some_and(|item| item.is_portable());
        let small = self.first_along(eye, forward, range, &loose, false).map(|(distance, item)| (item.form, distance));
        small.or(fixed)
    }

    /// L'objet le plus proche le long du rayon, à moins de `reach`.
    fn first_along(
        &self,
        eye: [f32; 3],
        forward: [f32; 3],
        reach: f32,
        hidden: &dyn Fn(u32) -> bool,
        activate: bool,
    ) -> Option<(f32, &Activatable)> {
        // La grille se parcourt sur la boîte du segment, et non sur un disque autour de l'œil :
        // un tir porte à des milliers d'unités, et le disque couvrirait cent fois plus de cases.
        let end: [f32; 3] = std::array::from_fn(|k| eye[k] + forward[k] * reach);
        let centre: [f32; 3] = std::array::from_fn(|k| (eye[k] + end[k]) * 0.5);
        let half = [(end[0] - eye[0]).abs() * 0.5 + PICK_RADIUS, (end[1] - eye[1]).abs() * 0.5 + PICK_RADIUS];
        let lo = span([centre[0] - half[0], centre[1] - half[1], 0.0], 0.0).0;
        let hi = span([centre[0] + half[0], centre[1] + half[1], 0.0], 0.0).0;
        let mut best: Option<(f32, &Activatable)> = None;
        let mut screen = None;
        let mut obstacle = f32::INFINITY;

        for gx in lo.0..=hi.0 {
            for gy in lo.1..=hi.1 {
                let Some(cell) = self.grid.get(&(gx, gy)) else { continue };
                for &index in cell {
                    let Entry { ref item, centre: target, radius, .. } = self.items[index as usize];
                    // Les cases de la sphère et celles du rayon forment deux rectangles. Ne
                    // tester l'objet qu'au premier coin de leur intersection évite de retenir
                    // les indices déjà vus, tout en gardant l'ordre de passage à égalité.
                    if (gx, gy) != lo {
                        let start = span(target, radius).0;
                        if (gx, gy) != (lo.0.max(start.0), lo.1.max(start.1)) {
                            continue;
                        }
                    }
                    if hidden(item.form) {
                        continue;
                    }
                    let struck = match &item.leaf {
                        Some(leaf) => leaf.hit(eye, forward),
                        None => ray_hits_sphere(eye, forward, target, radius),
                    };
                    let Some(along) = struck else {
                        continue;
                    };
                    if along > reach {
                        continue;
                    }
                    if best.is_none_or(|(closest, _)| along < closest) {
                        best = Some((along, item));
                    }
                    // La sphère d'une chaise peut contenir l'œil : sa distance vaut alors zéro
                    // dans toutes les directions. Pour E, relever aussi les écrans en vue.
                    if !activate {
                        continue;
                    }
                    match &item.kind {
                        b"FURN" | b"CONT" => {}
                        b"TERM" => {
                            let [x, y, z] = item.position;
                            let centre = [x, y, z + SCREEN_LIFT];
                            if let Some(d) = ray_hits_sphere(eye, forward, centre, SCREEN_RADIUS)
                                && d > 0.0 && d <= reach
                                && screen.is_none_or(|(nearest, _)| d < nearest)
                            {
                                screen = Some((d, item));
                            }
                        }
                        _ => obstacle = obstacle.min(along),
                    }
                }
            }
        }
        // Une porte ou une bouteille devant l'écran empêche de le sélectionner.
        if let Some((d, terminal)) = screen
            && d < obstacle
            && let Some((_, desk)) = best
            && terminal.above_desk(desk)
        {
            return screen;
        }
        best
    }

    fn verb_for<'a>(&'a self, item: &'a Activatable) -> &'a str {
        if let Some(verb) = &item.verb {
            return verb;
        }
        match (item.is_door() || &item.kind == b"CONT", item.is_portable()) {
            (true, _) => &self.verb_open,
            (false, true) => &self.verb_take,
            (false, false) => &self.verb_use,
        }
    }

    fn prompt_for(&self, item: &Activatable) -> String {
        let verb = self.verb_for(item);
        let prompt = match item.name.is_empty() {
            true => verb.to_string(),
            false => format!("{verb} {}", item.name),
        };
        match item.count > 1 {
            true => format!("{prompt} ({})", item.count),
            false => prompt,
        }
    }
}

/// Le centre de la sphère qu'on vise pour une référence posée : son origine, remontée à
/// hauteur d'homme. Voir [`PICK_LIFT`].
fn aim_point(position: [f32; 3]) -> [f32; 3] {
    [position[0], position[1], position[2] + PICK_LIFT]
}

/// Les cases de la grille que touche une sphère.
fn span(position: [f32; 3], radius: f32) -> ((i32, i32), (i32, i32)) {
    let cell = |v: f32| (v / GRID_STEP).floor() as i32;
    (
        (cell(position[0] - radius), cell(position[1] - radius)),
        (cell(position[0] + radius), cell(position[1] + radius)),
    )
}

/// Distance à laquelle le rayon entre dans la sphère, ou `None` s'il la manque.
///
/// Un objet dans lequel on se tient déjà compte comme touché à distance nulle : sans quoi on ne
/// pourrait pas activer ce qui nous entoure, comme un fauteuil dans lequel on est assis.
fn ray_hits_sphere(origin: [f32; 3], direction: [f32; 3], centre: [f32; 3], radius: f32) -> Option<f32> {
    let to_centre: [f32; 3] = std::array::from_fn(|i| centre[i] - origin[i]);
    let along = to_centre[0] * direction[0] + to_centre[1] * direction[1] + to_centre[2] * direction[2];
    let square = to_centre[0] * to_centre[0] + to_centre[1] * to_centre[1] + to_centre[2] * to_centre[2];

    if square <= radius * radius {
        return Some(0.0);
    }
    if along < 0.0 {
        return None;
    }
    // Distance du centre au rayon, au carré, par Pythagore.
    let gap = square - along * along;
    if gap > radius * radius {
        return None;
    }
    Some(along - (radius * radius - gap).sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::script::{Activation, Machine as Scripts};

    #[test]
    fn a_door_uses_the_heading_and_pitch_of_its_destination() {
        for (heading, east, north) in [
            (0.0_f32, 0.0, 1.0), (90.0, 1.0, 0.0), (180.0, 0.0, -1.0), (-90.0, -1.0, 0.0),
        ] {
            let (yaw, pitch) = arrival_angles([0.0, 0.0, heading.to_radians()]);
            let (y, x) = yaw.to_radians().sin_cos();
            assert!((x - east).abs() < 1e-5 && (y - north).abs() < 1e-5);
            assert_eq!(pitch, 0.0);
        }
        let (yaw, pitch) = arrival_angles([6.0_f32.to_radians(), 0.1, 73.0_f32.to_radians()]);
        assert!((yaw - 17.0).abs() < 1e-4 && (pitch + 6.0).abs() < 1e-4);
    }

    fn esm() -> esm::EsmContents {
        let mut esm = esm::EsmContents::default();
        esm.settings.insert("fmaxactivatedist".into(), 150.0);
        esm.texts.insert("sopen".into(), "Ouvrir".into());
        esm.texts.insert("sactivate".into(), "Activer".into());
        esm
    }

    fn item(form: u32, position: [f32; 3], kind: &[u8; 4], name: &str) -> Activatable {
        Activatable {
            centre: None,
            leaf: None,
            form,
            position,
            name: name.into(),
            kind: *kind,
            teleport: None,
            open_sound: 0, close_sound: 0, verb: None,
            item: 0,
            count: 1,
        }
    }

    /// Un objet qu'on ramasse, posé à `position`.
    fn portable(form: u32, position: [f32; 3], name: &str, count: i32) -> Activatable {
        Activatable { item: form + 0x1000, count, ..item(form, position, b"MISC", name) }
    }

    /// D'où l'on regarde : les yeux d'un personnage debout, à la hauteur du centre des sphères
    /// de visée. C'est la seule position dont les essais aient à parler.
    const EYE: [f32; 3] = [0.0, 0.0, PICK_LIFT];

    fn nothing_hidden(_: u32) -> bool {
        false
    }

    #[test]
    fn moving_between_cells_keeps_neighbours_and_the_original_reference() {
        let mut targets = Reachables::new(&esm());
        let start = [-GRID_STEP, GRID_STEP, 0.0];
        targets.add(portable(11, start, "Boîte", 3));
        targets.add(portable(12, start, "Voisine", 1));
        targets.bind_body(0, 11);
        assert_eq!(targets.body_of(11), Some(0));
        assert_eq!(targets.body_of(12), None);
        let down = [0.0, 0.0, -1.0];
        let old = [-GRID_STEP, GRID_STEP, 75.0];
        let new = [GRID_STEP, -GRID_STEP, 75.0];
        targets.move_body(0, [GRID_STEP, -GRID_STEP, 0.0]);
        assert_eq!(targets.aim(old, down, &nothing_hidden).unwrap().form, 12);
        assert_eq!(targets.aim(new, down, &nothing_hidden).unwrap().count, 3);
        // Son corps le connaît mieux que sa sphère : une balle ne le trouve plus par ici.
        assert_eq!(targets.shoot(new, down, 200.0, &nothing_hidden), None);
        assert!(targets.aim(new, down, &|id| id == 11).is_none());
        assert_eq!(targets.get(11).unwrap().position, start);
        targets.move_body(0, start);
        assert_eq!(targets.aim(old, down, &nothing_hidden).unwrap().form, 11);
        assert!(targets.aim(new, down, &nothing_hidden).is_none());
        assert_eq!(targets.grid.len(), 4);
        targets.bind_body(1, 11);
        targets.bind_body(1, 12);
        targets.move_body(0, new);
        assert_eq!(targets.body_of(11), None);
        assert_eq!(targets.body_of(12), Some(1));
        assert_eq!(targets.aim(old, down, &nothing_hidden).unwrap().form, 11);
    }

    #[test]
    fn visits_each_object_once_across_grid_corners() {
        let mut targets = Reachables::new(&esm());
        targets.add(item(7, [0.0; 3], b"DOOR", "Porte"));
        targets.add(item(8, [0.0; 3], b"DOOR", "Autre porte"));
        let visits = std::cell::Cell::new(0);
        let hidden = |_: u32| {
            visits.set(visits.get() + 1);
            false
        };
        let eye = [-2.0 * GRID_STEP, 0.0, PICK_LIFT];
        let hit = targets.first_along(eye, [1.0, 0.0, 0.0], 4.0 * GRID_STEP, &hidden, false);
        assert_eq!(hit.map(|(far, item)| (item.form, far)), Some((7, 2.0 * GRID_STEP - PICK_RADIUS)));
        assert_eq!(visits.get(), 2);
    }

    #[test]
    fn aims_even_if_the_first_cell_of_the_object_is_outside_the_query() {
        let mut targets = Reachables::new(&esm());
        targets.add(item(7, [40.0, 0.0, 0.0], b"DOOR", "Porte"));
        let eye = [100.0, -120.0, PICK_LIFT];
        let hit = targets.aim(eye, [0.0, 1.0, 0.0], &nothing_hidden);
        assert_eq!(hit.unwrap().form, 7);
    }

    #[test]
    fn aims_at_what_is_straight_ahead_and_names_it() {
        let mut reachables = Reachables::new(&esm());
        reachables.add(item(0x100, [100.0, 0.0, 0.0], b"DOOR", "Porte du saloon"));

        let target = reachables
            .aim(EYE, [1.0, 0.0, 0.0], &nothing_hidden)
            .expect("la porte est droit devant");
        assert_eq!(target.form, 0x100);
        assert_eq!(target.prompt, "Ouvrir Porte du saloon");
    }

    #[test]
    fn ignores_what_is_behind_or_out_of_reach() {
        let mut reachables = Reachables::new(&esm());
        reachables.add(item(0x100, [-100.0, 0.0, 0.0], b"DOOR", "Derrière"));
        reachables.add(item(0x101, [900.0, 0.0, 0.0], b"DOOR", "Trop loin"));

        assert!(reachables.aim(EYE, [1.0, 0.0, 0.0], &nothing_hidden).is_none());
    }

    /// Viser une porte derrière un caillou doit désigner le caillou : c'est le plus proche le long
    /// du rayon qui gagne, pas le mieux centré.
    #[test]
    fn the_nearest_along_the_ray_wins() {
        let mut reachables = Reachables::new(&esm());
        reachables.add(item(0x100, [140.0, 0.0, 0.0], b"DOOR", "Porte"));
        reachables.add(item(0x101, [60.0, 20.0, 0.0], b"ACTI", "Caillou"));

        let target = reachables.aim(EYE, [1.0, 0.0, 0.0], &nothing_hidden).expect("une cible");
        assert_eq!(target.form, 0x101);
        assert_eq!(target.prompt, "Activer Caillou");
    }

    /// Un objet éteint par un script ne se vise plus : `Disable` doit le rendre intouchable, pas
    /// seulement invisible.
    #[test]
    fn a_disabled_object_cannot_be_aimed_at() {
        let mut reachables = Reachables::new(&esm());
        reachables.add(item(0x100, [100.0, 0.0, 0.0], b"DOOR", "Porte"));

        assert!(reachables.aim(EYE, [1.0, 0.0, 0.0], &|form| form == 0x100).is_none());
    }

    #[test]
    fn the_screen_and_its_desk_can_be_aimed_at_separately() {
        // Déjà dans la sphère du bureau. En visant l'écran, le bureau gagnait à distance nulle.
        for kind in [b"FURN", b"CONT"] {
            let mut objects = Reachables::new(&esm());
            objects.add(item(1, [45.0, 0.0, 0.0], kind, "Bureau"));
            objects.add(item(2, [96.0, 0.0, 52.0], b"TERM", "Terminal"));
            let forward = [1.0, 0.0, 0.0];
            let aimed = objects.aim(EYE, forward, &nothing_hidden).unwrap();
            assert_eq!(aimed.form, 2);
            assert!(aimed.distance > 0.0 && aimed.distance < 96.0);
            assert_eq!(objects.aim(EYE, forward, &|id| id == 2).unwrap().form, 1);
            assert_eq!(objects.aim(EYE, [0.8, 0.0, -0.6], &nothing_hidden).unwrap().form, 1);
            assert_eq!(objects.aim(EYE, [0.8, 0.6, 0.0], &nothing_hidden).unwrap().form, 1);
            // La balle, elle, traverse la sphère du bureau, et nomme l'écran si c'est lui qui l'arrête.
            assert_eq!(objects.shoot(EYE, forward, 45.0, &nothing_hidden), None);
            assert_eq!(objects.shoot(EYE, forward, 96.0, &nothing_hidden), Some((2, 96.0)));
        }
    }

    #[test]
    fn a_nearby_screen_does_not_hide_an_object_in_front_of_it() {
        for obstacle in [
            portable(3, [45.0, 0.0, 72.0], "Bouteille", 1),
            item(3, [98.0, 0.0, 0.0], b"DOOR", "Porte"),
        ] {
            let mut objects = Reachables::new(&esm());
            objects.add(item(1, [117.0, 0.0, 0.0], b"CONT", "Bureau"));
            objects.add(obstacle);
            objects.add(item(2, [120.0, 0.0, 52.0], b"TERM", "Terminal"));
            let forward = [1.0, 0.0, 0.0];
            assert_eq!(objects.aim(EYE, forward, &nothing_hidden).unwrap().form, 3);
            assert_eq!(objects.aim(EYE, forward, &|id| id == 3).unwrap().form, 2);
            // Même avec une chaise autour de l'œil, l'écran ne passe pas devant l'obstacle.
            objects.add(item(4, [60.0, 0.0, 0.0], b"FURN", "Chaise"));
            assert_eq!(objects.aim(EYE, forward, &nothing_hidden).unwrap().form, 4);
            assert_eq!(objects.aim(EYE, forward, &|id| id == 3).unwrap().form, 2);
        }
    }

    #[test]
    fn a_distant_screen_does_not_take_over_a_nearer_desk() {
        // Écran hors de portée, puis à portée mais sur un autre meuble.
        for (desk, screen) in [(130.0, 177.0), (30.0, 132.0)] {
            let mut objects = Reachables::new(&esm());
            objects.add(item(2, [screen, 0.0, 52.0], b"TERM", "Terminal"));
            objects.add(item(1, [desk, 0.0, 0.0], b"CONT", "Bureau"));
            assert_eq!(objects.aim(EYE, [1.0, 0.0, 0.0], &nothing_hidden).unwrap().form, 1);
        }
    }

    #[test]
    fn an_object_without_a_name_still_offers_its_verb() {
        let mut reachables = Reachables::new(&esm());
        reachables.add(item(0x100, [100.0, 0.0, 0.0], b"ACTI", ""));

        let target = reachables.aim(EYE, [1.0, 0.0, 0.0], &nothing_hidden).unwrap();
        assert_eq!(target.prompt, "Activer");
    }

    /// Le regard oblique manque ce qui est de côté, sinon on activerait ce qu'on ne regarde pas.
    #[test]
    fn only_a_speaking_creature_gets_the_talk_prompt() {
        let mut data = esm::EsmContents::default();
        for (id, creature, allow_pc_dialogue) in [(1, false, false), (2, true, false), (3, true, true)] {
            data.actors.insert(id, esm::Actor { creature, allow_pc_dialogue, ..Default::default() });
            data.bases.insert(id + 100, id);
        }
        let scripts = Scripts::load(&data);
        assert_eq!(resident_action(&scripts, 101), Some(ResidentAction::Talk));
        assert_eq!(resident_action(&scripts, 102), None);
        assert_eq!(resident_action(&scripts, 103), Some(ResidentAction::Talk));
    }

    #[test]
    fn a_silent_creature_can_still_handle_activation() {
        let mut data = esm::EsmContents::default();
        data.actors.insert(2, esm::Actor { creature: true, ..Default::default() });
        data.scripts.insert(5, esm::Script {
            editor_id: "S".into(), kind: esm::ScriptKind::Object,
            source: "scn S\nbegin OnActivate\nDisable\nActivate\nend\n".into(),
            variables: vec![], indices: vec![],
        });
        let mut scripts = Scripts::load(&data);
        scripts.place(&esm::Reference {
            form_id: 102, base_id: 2, position: [0.; 3], rotation: [0.; 3], scale: 1.,
            worldspace: 0, cell: None, cell_form: 0, initially_disabled: false,
            teleport: None, linked: 0, radius_delta: None, count: 1, primitive: None,
        }, 5);
        assert_eq!(resident_action(&scripts, 102), Some(ResidentAction::Activate));
        assert!(scripts.is_present(102));
        assert_eq!(scripts.activate(102, 0x14), Activation::HandledThenDefault);
        assert!(!scripts.is_present(102));
    }

    #[test]
    fn looking_away_hits_nothing() {
        let mut reachables = Reachables::new(&esm());
        reachables.add(item(0x100, [100.0, 0.0, 0.0], b"DOOR", "Porte"));

        assert!(reachables.aim(EYE, [0.0, 1.0, 0.0], &nothing_hidden).is_none());
    }

    /// Deux bouteilles côte à côte sur une étagère : c'est celle qu'on vise qu'on prend, et non la
    /// plus proche de l'œil. Avec la sphère d'une porte, la première couvrait la seconde.
    #[test]
    fn neighbouring_small_objects_are_told_apart() {
        let mut reachables = Reachables::new(&esm());
        reachables.add(portable(0x100, [100.0, -15.0, PICK_LIFT], "Bière", 1));
        reachables.add(portable(0x101, [110.0, 15.0, PICK_LIFT], "Nuka-Cola", 1));

        let toward = |x: f32, y: f32| {
            let n = (x * x + y * y).sqrt();
            [x / n, y / n, 0.0]
        };
        let left = reachables.aim(EYE, toward(100.0, -15.0), &nothing_hidden).unwrap();
        let right = reachables.aim(EYE, toward(110.0, 15.0), &nothing_hidden).unwrap();
        assert_eq!(left.form, 0x100);
        assert_eq!(right.form, 0x101);
        assert!(reachables.aim(EYE, [1.0, 0.0, 0.0], &nothing_hidden).is_none(), "entre les deux, rien");
    }

    /// Ce qui se ramasse se « prend », et une pile dit combien elle en contient.
    #[test]
    fn a_portable_object_is_taken_and_counted() {
        let mut esm = esm();
        esm.texts.insert("stargettypetake".into(), "Prendre".into());
        let mut reachables = Reachables::new(&esm);
        reachables.add(portable(0x100, [80.0, 0.0, PICK_LIFT], "Cartouche 9 mm", 24));

        let target = reachables.aim(EYE, [1.0, 0.0, 0.0], &nothing_hidden).unwrap();
        assert_eq!(target.prompt, "Prendre Cartouche 9 mm (24)");
    }

    /// Le défaut que la sphère centrée sur l'origine causait : une porte est posée au sol, ses
    /// pieds sont donc un mètre sous le regard. Un personnage debout doit l'ouvrir en la regardant,
    /// pas en regardant le plancher devant elle.
    #[test]
    fn a_standing_look_reaches_a_door_resting_on_the_floor() {
        let mut reachables = Reachables::new(&esm());
        // Origine au sol, comme les 314 133 références du jeu.
        reachables.add(item(0x100, [120.0, 0.0, 0.0], b"DOOR", "Porte"));

        // Les yeux d'un homme debout sur ce même sol, regard horizontal.
        let eye = [0.0, 0.0, 1.70 * crate::game::player::UNITS_PER_METRE];
        let target = reachables.aim(eye, [1.0, 0.0, 0.0], &nothing_hidden);
        assert!(target.is_some(), "une porte droit devant doit être visée sans baisser les yeux");
    }

    #[test]
    fn what_surrounds_us_counts_as_touched() {
        assert_eq!(ray_hits_sphere([0.0; 3], [1.0, 0.0, 0.0], [10.0, 0.0, 0.0], 72.0), Some(0.0));
    }
}
