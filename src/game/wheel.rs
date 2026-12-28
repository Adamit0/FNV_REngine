//! La roue des ordres aux compagnons (`companion_wheel_menu.xml`).
//!
//! Huit parts autour d'un cercle, que l'on choisit en poussant la souris dans leur direction. Le XML
//! donne à chacune son arc (`user2` à `user3`, en radians depuis le haut, dans le sens des aiguilles
//! d'une montre), sa couronne (`user4` à `user5`) et deux jeux d'icônes : `user11` choisit lequel,
//! `user10` dit si la part est désignée.
//!
//! Une part montre l'ordre que l'on va donner, pas l'état du moment : « Attendre ici » à qui suit, « Me
//! suivre » à qui attend. Les ordres eux-mêmes sont des sujets de dialogue du plugin
//! (`FollowersWait`, `FollowersTrade`...) : ce sont les scripts de la réponse qui les exécutent, pour
//! les compagnons du jeu comme pour ceux des extensions.

use super::tile::{Placement, SystemColors, TileId, Tiles};
use crate::formats::esm::EsmContents;
use crate::render::ui::{DrawList, Rect};

pub const EXIT: usize = 100;

/// Ce que commande chaque part, dans l'ordre des `id` du XML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Aggression,
    Stimpak,
    Wait,
    Talk,
    BackUp,
    Distance,
    Inventory,
    Weapon,
}

pub const ORDERS: [Order; 8] = [
    Order::Aggression, Order::Stimpak, Order::Wait, Order::Talk, Order::BackUp, Order::Distance, Order::Inventory, Order::Weapon,
];

/// Les tuiles des parts, dans le même ordre.
const TILES: [&str; 8] = [
    "cwm_button_aggressive_passive", "cwm_button_use_stim", "cwm_button_stay_follow", "cwm_button_talk_to",
    "cwm_button_back_up", "cwm_button_near_far", "cwm_button_open_inventory", "cwm_button_ranged_melee",
];

impl Order {
    /// Le sujet que le joueur lance, selon que la part montre sa seconde icône ou non.
    pub fn topic(self, second: bool) -> Option<u32> {
        Some(match (self, second) {
            (Order::Aggression, false) => 0x0011_EBCC,
            (Order::Aggression, true) => 0x0011_EBCD,
            (Order::Wait, false) => 0x0003_7082,
            (Order::Wait, true) => 0x0003_7071,
            (Order::Distance, false) => 0x0003_7077,
            (Order::Distance, true) => 0x0003_7074,
            (Order::Weapon, false) => 0x0003_707B,
            (Order::Weapon, true) => 0x0003_707A,
            (Order::Inventory, _) => 0x0003_7072,
            _ => return None,
        })
    }

    fn label(self, second: bool) -> (&'static str, &'static str) {
        match (self, second) {
            (Order::Aggression, false) => ("sCWheelBePassive", "Passivité"),
            (Order::Aggression, true) => ("sCWheelBeAggressive", "Agressivité"),
            (Order::Stimpak, _) => ("sCWheelUseStimpak", "Utiliser Stimpak"),
            (Order::Wait, false) => ("sCWheelFollowMe", "Me suivre"),
            (Order::Wait, true) => ("sCWheelWaitHere", "Attendre ici"),
            (Order::Talk, _) => ("sCWheelTalkTo", "Parler à"),
            (Order::BackUp, _) => ("sCWheelBackUp", "Reculer"),
            (Order::Distance, false) => ("sCWheelStayClose", "Rester tout près"),
            (Order::Distance, true) => ("sCWheelKeepDistance", "Rester à distance"),
            (Order::Inventory, _) => ("sCWheelOpenInventory", "Ouvrir l'inventaire"),
            (Order::Weapon, false) => ("sCWheelUseMelee", "Au corps à corps"),
            (Order::Weapon, true) => ("sCWheelUseRanged", "À distance"),
        }
    }
}

/// L'état d'une part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Slice {
    /// L'ordre peut être donné. Sans quoi la part s'efface et ne se laisse pas choisir.
    pub open: bool,
    /// Elle montre sa seconde icône : attaquer, attendre, s'éloigner, tirer.
    pub second: bool,
}

/// La roue ouverte sur quelqu'un.
pub struct Wheel {
    pub who: u32,
    pub name: String,
    pub stimpaks: i32,
    pub slices: [Slice; 8],
    chosen: Option<usize>,
    /// Où la roue est à l'écran, relevé au dernier dessin.
    ring: Option<Ring>,
}

#[derive(Debug, Clone, Copy)]
struct Ring {
    center: [f32; 2],
    inner: f32,
}

/// L'arc d'une part, en radians depuis le haut : `None` si la direction tombe dans l'un des deux vides.
fn slice_at(arcs: &[(f32, f32)], angle: f32) -> Option<usize> {
    arcs.iter().position(|&(from, to)| (from..to).contains(&angle))
}

/// Les arcs du XML : quatre parts à droite, quatre à gauche, de trente degrés chacune.
fn arcs() -> [(f32, f32); 8] {
    let step = std::f32::consts::FRAC_PI_6;
    std::array::from_fn(|i| {
        let from = step * (1 + i + if i > 3 { 2 } else { 0 }) as f32;
        (from, from + step)
    })
}

impl Wheel {
    pub fn new(who: u32, name: String, stimpaks: i32, slices: [Slice; 8]) -> Self {
        Self { who, name, stimpaks, slices, chosen: None, ring: None }
    }

    /// La souris désigne une direction. Au centre, elle ne désigne rien ; au-delà du bord, elle compte
    /// encore, pour qui pousse la souris sans viser.
    pub fn point(&mut self, at: [f32; 2]) {
        let Some(ring) = self.ring else { return };
        let (x, y) = (at[0] - ring.center[0], at[1] - ring.center[1]);
        if x.hypot(y) < ring.inner {
            self.chosen = None;
            return;
        }
        self.chosen = self.aimed([x, y]);
    }

    fn aimed(&self, [x, y]: [f32; 2]) -> Option<usize> {
        let angle = x.atan2(-y).rem_euclid(std::f32::consts::TAU);
        slice_at(&arcs(), angle).filter(|&i| self.slices[i].open)
    }

    /// Relâcher le stick garde le choix. S'il reste sur la même part, la souris
    /// peut reprendre la main. Signaler une nouvelle part pour le son de survol.
    pub(crate) fn point_stick(&mut self, stick: &mut [f32; 2], previous: [f32; 2]) -> bool {
        if *stick == [0.; 2] || *stick == previous {
            return false;
        }
        // Viser à mi-course. Sur le retour, attendre 35 % pour réarmer : autour
        // de 50 %, un tremblement ne doit pas reprendre le choix du clavier.
        let [x, y] = *stick;
        let length = x.hypot(y);
        if length < 0.5 {
            *stick = if length < 0.35 { [0.; 2] } else { previous };
            return false;
        }
        let next = self.aimed(*stick);
        if previous != [0.; 2] {
            let last = self.aimed(previous);
            if next.is_some() && next == last {
                return false;
            }
            // À la frontière de deux ordres, attendre deux degrés de mouvement.
            // Garder le dernier axe accepté pour qu'un geste lent finisse par passer.
            // Une part fermée ou un vide annule le choix immédiatement.
            let [a, b] = previous;
            if next.is_some() == last.is_some() && (x * b - y * a).abs() < (x * a + y * b) * 2_f32.to_radians().tan() {
                *stick = previous;
                return false;
            }
        }
        let changed = next != self.chosen;
        self.chosen = next;
        changed && next.is_some()
    }

    /// Tourne d'une part, en sautant celles qui sont fermées.
    pub fn turn(&mut self, delta: i32) {
        let start = self.chosen.map_or(if delta > 0 { 7 } else { 0 }, |i| i as i32);
        self.chosen = (1..=8).map(|n| (start + n * delta).rem_euclid(8) as usize).find(|&i| self.slices[i].open);
    }

    pub fn order(&self) -> Option<(Order, bool)> {
        self.chosen.map(|i| (ORDERS[i], self.slices[i].second))
    }
}

pub struct Panel {
    root: TileId,
    ring: TileId,
    exit: TileId,
    label: TileId,
    context: TileId,
    slices: [TileId; 8],
}

impl Panel {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let root = tiles.load_menu("companion_wheel_menu.xml")?;
        // Les réponses se disent en sous-titre, une fois la roue refermée.
        if let Some(subtitle) = tiles.find(root, "CWM_Subtitle") {
            tiles.set(subtitle, "visible", false);
        }
        let find = |name: &str| tiles.find(root, name);
        let slices: Vec<TileId> = TILES.iter().filter_map(|name| find(name)).collect();
        Some(Self {
            ring: find("CWM_MainRect")?,
            exit: find("CWM_Button_Exit")?,
            label: find("CWM_ButtonPreviewText")?,
            context: find("CWM_ButtonContextText")?,
            slices: slices.try_into().ok()?,
            root,
        })
    }

    pub fn draw(
        &mut self, tiles: &mut Tiles, list: &mut DrawList, colors: &SystemColors, esm: &EsmContents, wheel: &mut Wheel,
    ) -> Vec<(Rect, usize)> {
        for (i, (&tile, slice)) in self.slices.iter().zip(wheel.slices).enumerate() {
            tiles.set(tile, "user10", f32::from(wheel.chosen == Some(i)));
            tiles.set(tile, "user11", f32::from(slice.second));
            tiles.set(tile, "visible", slice.open);
        }
        let order = wheel.order();
        let text = order.map_or(String::new(), |(order, second)| {
            let (key, usual) = order.label(second);
            esm.text(key, usual).trim().to_string()
        });
        tiles.set(self.label, "string", text);
        let context = match order {
            Some((Order::Stimpak, _)) => format!("{} ({})", wheel.name, wheel.stimpaks),
            _ => wheel.name.clone(),
        };
        tiles.set(self.context, "string", context);
        let hot = tiles.draw(self.root, list, colors, Placement::default());
        wheel.ring = hot.iter().find(|spot| spot.tile == self.ring).map(|spot| Ring {
            center: [spot.rect.x + spot.rect.width * 0.5, spot.rect.y + spot.rect.height * 0.5],
            inner: tiles.get(self.slices[0], "user4").num(),
        });
        hot.iter().filter(|spot| spot.tile == self.exit).map(|spot| (spot.rect, EXIT)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> Wheel {
        let mut wheel = Wheel::new(1, "Boone".into(), 3, [Slice { open: true, second: true }; 8]);
        wheel.ring = Some(Ring { center: [500.0, 400.0], inner: 76.0 });
        wheel
    }

    #[test]
    fn the_mouse_picks_the_slice_it_points_to() {
        let mut wheel = open();
        for (at, order) in [
            ([640.0, 200.0], Order::Aggression),
            ([800.0, 330.0], Order::Stimpak),
            ([800.0, 470.0], Order::Wait),
            ([640.0, 600.0], Order::Talk),
            ([360.0, 600.0], Order::BackUp),
            ([200.0, 470.0], Order::Distance),
            ([200.0, 330.0], Order::Inventory),
            ([360.0, 200.0], Order::Weapon),
        ] {
            wheel.point(at);
            assert_eq!(wheel.order(), Some((order, true)), "{at:?}");
        }
        wheel.point([510.0, 390.0]);
        assert_eq!(wheel.order(), None, "au centre, rien");
        wheel.point([500.0, 100.0]);
        assert_eq!(wheel.order(), None, "en haut, le titre");
    }

    #[test]
    fn the_right_stick_selects_a_slice_without_taking_it_back_from_the_mouse() {
        let mut wheel = open();
        for (i, (from, to)) in arcs().into_iter().enumerate() {
            let mid = (from + to) * 0.5;
            let mut stick = [mid.sin(), -mid.cos()];
            assert!(wheel.point_stick(&mut stick, [0.; 2]));
            assert_eq!(wheel.order(), Some((ORDERS[i], true)));
            assert!(!wheel.point_stick(&mut [0.; 2], stick));
            assert_eq!(wheel.order(), Some((ORDERS[i], true)));
        }
        let mut talk = [0.7, 0.7];
        assert!(wheel.point_stick(&mut talk, [0.; 2]));
        wheel.point([800., 330.]);
        let mut soft = [0.35, 0.35];
        assert!(!wheel.point_stick(&mut soft, talk));
        assert_eq!(soft, talk);
        assert!(!wheel.point_stick(&mut [0.71, 0.69], soft));
        assert_eq!(wheel.order(), Some((Order::Stimpak, true)));
        let mut release = [0.11, 0.];
        assert!(!wheel.point_stick(&mut release, soft));
        assert_eq!(release, [0.; 2]);
        wheel.slices[3].open = false;
        assert!(!wheel.point_stick(&mut talk, release));
        assert_eq!(wheel.order(), None);
        wheel.turn(1);
        assert!(!wheel.point_stick(&mut [0., 1.], [0.; 2]));
        assert_eq!(wheel.order(), None);
    }

    #[test]
    fn a_trembling_stick_keeps_the_order_until_it_crosses_the_boundary() {
        let mut wheel = open();
        let mut last = [1., -0.001];
        assert!(wheel.point_stick(&mut last, [0.; 2]));
        let mut near = [1., 0.001];
        assert!(!wheel.point_stick(&mut near, last));
        assert_eq!(wheel.order(), Some((Order::Stimpak, true)));
        let mut past = [1., 0.1];
        assert!(wheel.point_stick(&mut past, near));
        assert_eq!(wheel.order(), Some((Order::Wait, true)));
        wheel.slices[1].open = false;
        assert!(!wheel.point_stick(&mut [1., -0.001], [1., 0.001]));
        assert_eq!(wheel.order(), None);
    }

    #[test]
    fn a_closed_slice_cannot_be_chosen() {
        let mut wheel = open();
        wheel.slices[1].open = false;
        wheel.point([800.0, 330.0]);
        assert_eq!(wheel.order(), None);
        wheel.turn(1);
        assert_eq!(wheel.chosen, Some(0));
        wheel.turn(1);
        assert_eq!(wheel.chosen, Some(2), "elle se saute");
        wheel.turn(-1);
        assert_eq!(wheel.chosen, Some(0));
    }

    /// Le menu du jeu a ses huit parts, là où ce module les attend.
    #[test]
    #[ignore]
    fn the_games_wheel_has_its_eight_slices() {
        use crate::{game::tile::Library, vfs::VirtualFileSystem};
        let vfs = std::sync::Arc::new(VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap());
        let settings = crate::render::world::game_settings(&vfs);
        let mut tiles = Tiles::new(Library::load(vfs, &settings, Default::default()));
        let mut panel = Panel::build(&mut tiles).unwrap();
        for (tile, (from, to)) in panel.slices.iter().zip(arcs()) {
            assert!((tiles.get(*tile, "user2").num() - from).abs() < 0.001);
            assert!((tiles.get(*tile, "user3").num() - to).abs() < 0.001);
        }
        let (mut list, mut wheel) = (DrawList::default(), open());
        let hits = panel.draw(&mut tiles, &mut list, &Default::default(), &EsmContents::default(), &mut wheel);
        assert_eq!(hits.len(), 1);
        let ring = wheel.ring.unwrap();
        wheel.point([ring.center[0] + 250.0, ring.center[1] - 60.0]);
        assert_eq!(wheel.order(), Some((Order::Stimpak, true)));
    }
}
