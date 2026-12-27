//! Les manettes empruntent les commandes du clavier. Seuls changent les
//! raccourcis que le menu affiche, jamais le texte du bouton ni son action.
use super::{TileId, Tiles, Value};

#[derive(Clone, Copy)]
pub(in crate::game) enum Button { A, B, X, Y }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Buttons {
    #[default]
    Keyboard,
    Xbox,
    PlayStation,
}

impl Tiles {
    /// Associer l'action au bouton, sans écraser la traduction ni ses expressions XML.
    pub(in crate::game) fn button(&mut self, root: TileId, name: &str, key: Button) -> Option<TileId> {
        let id = self.find(root, name)?;
        self.tiles[id].button = Some(key);
        self.invalidate();
        Some(id)
    }

    /// Se fier à la famille signalée par SDL, y compris via Steam Input.
    pub(in crate::game) fn button_hints(&mut self, pad: Option<&str>) {
        let buttons = match pad {
            Some("Xbox") => Buttons::Xbox,
            Some("DualShock" | "DualSense") => Buttons::PlayStation,
            _ => Buttons::Keyboard,
        };
        if self.buttons != buttons {
            self.buttons = buttons;
            self.invalidate();
        }
    }
}

impl Buttons {
    pub(super) fn hint(self, key: Button, value: Value) -> Value {
        let Value::Str(mut label) = value else { return value };
        if label.trim().is_empty() {
            return Value::Str(label);
        }
        let pad = match self {
            Self::Keyboard => {
                // Les raccourcis sont dessinés seuls. Certaines chaînes du jeu
                // n'apportent que la parenthèse fermante, ou manquent sans plugin.
                if label.eq_ignore_ascii_case("sPCMenuHintA") {
                    label = "(A)".into();
                } else if label.eq_ignore_ascii_case("sPCMenuHintRMB") {
                    label = "(RMB)".into();
                } else if label.ends_with(')') && !label.contains('(') {
                    label.insert(0, '(');
                }
                return Value::Str(label);
            }
            Self::Xbox => match key {
                Button::A => "(A)", Button::B => "(B)", Button::X => "(X)", Button::Y => "(Y)",
            },
            Self::PlayStation => match key {
                Button::A => "(Croix)", Button::B => "(Rond)", Button::X => "(Carré)", Button::Y => "(Triangle)",
            },
        };
        if let Some((prefix, _)) = label.rsplit_once('(') && label.ends_with(')') && !prefix.is_empty() {
            return Value::Str(format!("{prefix}{pad}"));
        }
        Value::Str(pad.to_owned())
    }
}
