//! Le menu fourni par l'installation. Les traits du modèle body_part_percent
//! choisissent eux-mêmes les textures, les polices et la géométrie des repères.

use super::{Action, Rect, Selection, Target};
use crate::formats::esm::EsmContents;
use crate::game::hud::{Enemy, Hud, HudState};
use crate::game::tile::{Placement, ScreenInfo, SystemColors, TileId, Tiles};
use crate::render::ui::DrawList;

pub struct Panel {
    hud: Hud,
    branch: TileId,
    controls: [(TileId, Action); 3],
    labels: Vec<TileId>,
    price: Option<TileId>,
}

// Le GMST du clic droit fournit « BDS) » en français. Le modèle XML
// dessine ce texte seul. Conserver le nom localisé et les libellés des mods.
fn shortcut(label: &str) -> String {
    if label.eq_ignore_ascii_case("sPCMenuHintRMB") {
        "(RMB)".into()
    } else if label.ends_with(')') && !label.contains('(') {
        format!("({label}")
    } else {
        label.into()
    }
}

impl Panel {
    pub fn build(t: &mut Tiles, data: &EsmContents) -> Option<Self> {
        let root = t.load_menu("vats_menu.xml")?;
        let branch = t.find(root, "GlowBranch")?;
        t.set(root, "alpha", 255.);
        // La première étape est l'acquisition, sans file d'attaques.
        for name in ["accept_button", "special_attack_button", "special_attack_2_button", "queued_actions", "separator"] {
            if let Some(id) = t.find(root, name) {
                t.set(id, "visible", false);
            }
        }
        let back = t.find(root, "return_button")?;
        if let crate::game::tile::Value::Str(hint) = t.get(back, "_PCButtonText") {
            t.set(back, "_PCButtonText", shortcut(&hint));
        }
        let controls = [
            (t.find(root, "left_arrow")?, Action::NextTarget(-1)),
            (t.find(root, "right_arrow")?, Action::NextTarget(1)),
            (back, Action::Exit),
        ];
        let label = t.instantiate(branch, "body_part_percent")?;
        t.find(label, "chance_to_hit")?;
        t.find(label, "limb_name")?;
        let hud = Hud::on_menu(t, data, root, false);
        // La même ligne sous la jauge que le chargeur en jeu. Une interface
        // personnalisée sans ce modèle garde le reste de la visée.
        let price = t.find(root, "ActionPoints").and_then(|rect| {
            let line = t.instantiate(rect, "template_justify_right_text")?;
            t.set(line, "x", t.num(rect, "width") - 34.);
            t.set(line, "y", 76.);
            t.set(line, "alpha", 255.);
            Some(line)
        });
        Some(Self { hud, branch, controls, labels: vec![label], price })
    }

    pub fn draw(&mut self, t: &mut Tiles, list: &mut DrawList, colors: &SystemColors, state: &HudState, view: &mut Selection) {
        let target = &view.targets[view.target];
        let enemy = Enemy { name: target.name.clone(), health: target.health, aimed: true, alpha: 1. };
        self.hud.update(
            t,
            &HudState { health: state.health, action_points: state.action_points, enemy: Some(enemy), ..Default::default() },
        );
        if let Some(price) = self.price {
            let text = view.readout();
            t.set(price, "visible", text.is_some());
            t.set(price, "string", text.unwrap_or_default());
        }
        for (id, action) in self.controls {
            t.set(id, "visible", action == Action::Exit || view.targets.len() > 1);
            t.set(id, "mouseover", view.hover == Some(action));
        }
        // Recycler les mêmes exemplaires en changeant de cible ou en revenant dans le menu.
        while self.labels.len() < target.limbs.len() {
            let Some(label) = t.instantiate(self.branch, "body_part_percent") else { break };
            self.labels.push(label);
        }
        view.hot.clear();
        let screen = t.screen();
        view.bones.clear();
        view.bones.extend(target.limbs.iter().map(|l| [l.point[0] * screen.width, l.point[1] * screen.height]));
        let controls: Vec<_> = self
            .controls
            .iter()
            .filter(|(id, _)| t.get(*id, "visible").truthy())
            .map(|&(id, _)| Rect::new(t.num(id, "x"), t.num(id, "y"), t.num(id, "width"), t.num(id, "height")))
            .collect();
        let positions = arrange(screen, target, &controls);
        for (i, &label) in self.labels.iter().enumerate() {
            t.set(label, "visible", i < target.limbs.len());
            let Some(limb) = target.limbs.get(i) else { continue };
            let ([x, y], style) = positions[i];
            let selected = i == view.limb;
            t.set(label, "x", x);
            t.set(label, "y", y);
            t.set(label, "alpha", if selected { 255. } else { 160. });
            t.set(label, "depth", if selected { 4. } else { 1. });
            t.set(label, "_LimbName", limb.name.as_str());
            t.set(label, "_LimbNameVisible", selected);
            t.set(label, "_MeterPercent", limb.condition);
            t.set(label, "string", limb.chance.map_or_else(|| "--".into(), |n| format!("~{n}%")));
            // Dans les entités actuelles, &up; et &left; valent tous deux 1.
            // Donner explicitement le numéro du séparateur attendu par le XML.
            t.set(label, "_chanceToHitType", style);
            t.set(label, "justify", if style == 3 { 2 } else { 1 });
            view.hot.push((Rect::new(x - 66., y - 52., 132., 92.), Action::Pick(i)));
        }
        let hot = t.draw(self.hud.root, list, colors, Placement::default());
        for spot in hot {
            if let Some(&(_, action)) = self.controls.iter().find(|(id, _)| *id == spot.tile) {
                view.hot.insert(0, (spot.rect, action));
            }
        }
    }
}

/// Le tronc et la tête ont leur propre séparateur. Pour les autres membres
/// c'est le côté à l'écran qui compte, même quand la cible nous tourne le dos.
/// Écarter les libellés des membres proches sans déplacer le personnage.
fn arrange(screen: ScreenInfo, target: &Target, controls: &[Rect]) -> Vec<([f32; 2], i32)> {
    let [cx, cy] = target.point();
    let (w, h) = (screen.width, screen.height);
    let mut positions = vec![([0.; 2], 0); target.limbs.len()];
    let mut taken = controls.to_vec();
    // Priorité au tronc puis à la tête, même si le plugin range les pattes avant.
    let mut order: Vec<_> = (0..target.limbs.len()).collect();
    order.sort_by_key(|&i| target.limbs[i].kind);
    for i in order {
        let limb = &target.limbs[i];
        let [u, v] = limb.point;
        let (x, y, style) = match limb.kind {
            0 => (u * w, v * h + 36., 3),
            1 | 2 => (u * w, (v * h - 75.).min(cy * h - 100.), 4),
            _ if u < cx => ((u * w - 60.).min(cx * w - 187.), v * h, 1),
            _ => ((u * w + 60.).max(cx * w + 227.), v * h, 2),
        };
        let margin = (screen.crop[0] + 120.).min(w * 0.5);
        let x = x.clamp(margin, w - margin);
        let y = y.clamp(90., (h - 195.).max(90.));
        // Garder libres les flèches et le bouton Retour. En bord d'écran
        // une deuxième colonne vaut mieux qu'un libellé posé sur le bouton.
        let offsets = [0., 1., -1., 2., -2., 3., -3., 4., -4., 5., -5.];
        let mut candidates =
            offsets.into_iter().flat_map(|dx| offsets.into_iter().map(move |dy| [x + 218. * dx, y + 128. * dy]));
        let [px, py] = candidates
            .find(|&[px, py]| {
                if px < margin || px > w - margin || py < 90. || py > h - 170. {
                    return false;
                }
                let r = bounds([px, py], style);
                !taken.iter().any(|other| overlaps(r, *other))
            })
            .unwrap_or([x, y]);
        taken.push(bounds([px, py], style));
        positions[i] = ([px, py], style);
    }
    positions
}

fn bounds([x, y]: [f32; 2], style: i32) -> Rect {
    // Enveloppes des séparateurs de 256 × 128 (marges transparentes déduites)
    // et du nom qui apparaît quand le joueur désigne la partie.
    match style {
        3 => Rect::new(x - 83., y - 78., 216., 164.),
        4 => Rect::new(x - 82., y - 80., 198., 118.),
        _ => Rect::new(x - 90., y - 74., 180., 118.),
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::tile::Library;
    use crate::game::vats::Limb;
    use crate::render::ui::{self, Command};

    fn person(form: u32, x: f32) -> Target {
        let limbs = [("Tête", 1), ("Tronc", 0), ("Bras", 3), ("Jambe", 7)].map(|(name, kind)| Limb {
            name: name.into(),
            kind,
            point: [x, 0.5],
            chance: Some(73),
            condition: if form == 1 { 1. } else if kind == 1 { 0. } else { 0.25 },
        });
        Target { form, name: "Voyageur".into(), health: 0.5, limbs: limbs.into() }
    }

    #[test]
    fn labels_separate_even_at_a_distance() {
        for x in [0., 0.5, 1.] {
            let positions = arrange(ScreenInfo { width: 1280., height: 960., crop: [15., 15.] }, &person(1, x), &[]);
            for (i, &([x, y], _)) in positions.iter().enumerate() {
                assert!((60. ..=1220.).contains(&x) && (60. ..=820.).contains(&y));
                for &([ox, oy], _) in &positions[..i] {
                    assert!((x - ox).abs() > 130. || (y - oy).abs() > 95.);
                }
            }
        }
    }

    #[test]
    fn the_back_hint_keeps_the_installed_key_name() {
        assert_eq!(shortcut("BDS)"), "(BDS)");
        assert_eq!(shortcut("sPCMenuHintRMB"), "(RMB)");
        for label in ["(RMB)", "Retour (Souris)", "Clic droit", ""] {
            assert_eq!(shortcut(label), label);
        }
    }

    #[test]
    fn no_screen_without_the_original_template() {
        let mut t = Tiles::new(Library::default());
        assert!(Panel::build(&mut t, &EsmContents::default()).is_none());
    }

    #[test]
    #[ignore = "nécessite les archives et le menu V.A.T.S. d'origine"]
    fn installed_vats_menu_uses_the_bones_labels_and_controls() {
        let vfs = std::sync::Arc::new(crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap());
        let ini = crate::render::world::game_settings(&vfs);
        let mut data = EsmContents::default();
        data.texts.insert("sreturn".into(), "Retour".into());
        data.texts.insert("spcmenuhintrmb".into(), "BDS)".into());
        let mut t = Tiles::new(Library::load(vfs, &ini, data.texts.clone()));
        let mut panel = Panel::build(&mut t, &data).unwrap();
        let mut list = DrawList::default();
        let state = HudState { health: [60., 100.], action_points: [40., 60.], ..Default::default() };
        let mut view = Selection::new(vec![person(1, 0.5), person(2, 0.99)]).unwrap();
        for (w, h) in [(1024, 768), (1280, 720), (3440, 1440)] {
            let [width, height] = ui::canvas_size(w, h);
            for (form, y) in [(2, 0.72), (2, 0.19), (1, 0.5)] {
                view.restore(form, 0);
                for limb in &mut view.targets[view.target].limbs {
                    limb.point[1] = y;
                }
                t.set_screen(ScreenInfo { width, height, crop: [15., 15.] });
                list.clear();
                panel.draw(&mut t, &mut list, &SystemColors::default(), &state, &mut view);
                // Les repères sont réutilisés. En changeant de cible, la tête
                // vide et le tronc blessé ne doivent pas passer à l'autre acteur.
                for (i, &label) in panel.labels.iter().enumerate() {
                    let meter = t.find(label, "meter").unwrap();
                    let expected = if form == 1 { 1. } else if i == 0 { 0. } else { 0.25 };
                    assert_eq!(t.num(meter, "_Value"), expected);
                }
                let texts: Vec<_> = list
                    .commands()
                    .filter_map(|cmd| match cmd {
                        Command::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                let controls: Vec<_> =
                    view.hot.iter().filter(|(_, a)| !matches!(a, Action::Pick(_))).map(|(r, _)| *r).collect();
                for (r, action) in &view.hot {
                    if matches!(action, Action::Pick(_)) {
                        assert!(!controls.iter().any(|c| overlaps(*r, *c)));
                    }
                }
                assert!(texts.contains(&"(BDS)") && !texts.contains(&"BDS)"), "{texts:?}");
                assert_eq!(texts.iter().filter(|&&s| s == "~73%").count(), 4, "{texts:?}");
                assert!(texts.contains(&"Tronc") && texts.contains(&"Voyageur") && !texts.contains(&"Tête"), "{texts:?}");
                assert!(
                    list.commands().any(
                        |c| matches!(c, Command::Image { path, .. } if path.to_lowercase().contains("vats_head_divider."))
                    )
                );
                for action in [Action::Exit, Action::NextTarget(-1), Action::NextTarget(1), Action::Pick(2)] {
                    let (rect, _) =
                        view.hot.iter().find(|(_, a)| *a == action).unwrap_or_else(|| panic!("{action:?} {:?}", view.hot));
                    assert_eq!(view.at([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]), Some(action));
                }
            }
        }
        // Un changement de cible ne laisse aucun ancien repère cliquable.
        view.targets[1].limbs.truncate(1);
        view.apply(Action::NextTarget(1));
        assert!(view.hot.is_empty());
        list.clear();
        panel.draw(&mut t, &mut list, &SystemColors::default(), &state, &mut view);
        assert_eq!(panel.labels.len(), 4);
        assert_eq!(view.hot.iter().filter(|(_, a)| matches!(a, Action::Pick(_))).count(), 1);
        assert!(list.commands().any(|c| matches!(c, Command::Text { text, .. } if text == "Tête")));
    }
}
