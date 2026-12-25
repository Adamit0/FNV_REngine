//! Les ficelles des scènes : un déclencheur tiré à la main, un nom d'emprunt, une météo imposée, une
//! sauvegarde avant le danger.
//!
//! Ce sont de petites fonctions, mais une quête s'arrête net sans elles : 158 appels de `EnterTrigger`
//! préparent une salle ou déclenchent la suite, et `AddItemHealthPercent` *donne* des objets — sans lui,
//! 154 récompenses ne parvenaient pas au joueur.

use super::*;

/// Ce que ces fonctions laissent derrière elles, et qu'une sauvegarde retient.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Stagecraft {
    /// Le nom d'emprunt de chacun, par le FormID du texte qui le porte.
    aliases: HashMap<u32, u32>,
    /// La météo qu'un script impose, ou zéro.
    weather: u32,
    /// Les scripts interdisent le voyage rapide, ou la sauvegarde, ou l'attente.
    grounded: bool,
}

/// Le genre d'un record, tel que `RemoveAllTypedItems` le numérote. Les scripts du jeu n'emploient que ces
/// cinq-là.
fn number_of(kind: esm::ItemKind) -> u32 {
    match kind {
        esm::ItemKind::Apparel => 24,
        esm::ItemKind::Weapon => 40,
        esm::ItemKind::Ammo => 41,
        esm::ItemKind::Aid => 47,
        _ => 31,
    }
}

impl Machine {
    /// Le nom sous lequel on connaît cette référence : celui qu'un script lui a donné, le sien, ou celui de
    /// son modèle.
    pub fn known_as(&self, form: u32) -> Option<&str> {
        let alias = self.stagecraft.aliases.get(&form).and_then(|text| self.names.get(text));
        alias.or_else(|| self.names.get(&form)).or_else(|| self.names.get(&self.base_of(form))).map(String::as_str)
    }

    /// La météo qu'un script impose.
    pub fn forced_weather(&self) -> Option<u32> {
        Some(self.stagecraft.weather).filter(|&weather| weather != 0)
    }

    /// Un script interdit-il de voyager d'un bond ?
    pub fn is_grounded(&self) -> bool {
        self.stagecraft.grounded
    }

    /// Reprend à quelqu'un tous ses objets d'un genre, sauf ceux de la liste `spared`.
    fn take_kind(&mut self, on: u32, to: u32, kind: u32, spared: u32) {
        let bag: Vec<(u32, i32)> = match on == self.player_form {
            true => self.player.inventory.iter().map(|(&item, &count)| (item, count)).collect(),
            false => self.content(on, &[]).iter().map(|(&item, &count)| (item, count)).collect(),
        };
        for (item, count) in bag {
            let known = self.item_kinds.get(&item).copied();
            if known != Some(kind) || (spared != 0 && self.talk.form_lists.contains(spared, item)) {
                continue;
            }
            match on == self.player_form {
                true => self.give(item, -count),
                false => {
                    self.stow(on, item, -count);
                }
            }
            match to {
                0 => {}
                to if to == self.player_form => self.give(item, count),
                to => {
                    self.stow(to, item, count);
                }
            }
        }
    }

    pub(super) fn call_stagecraft(&mut self, func: Func, on: u32, values: &[Value], raw: &[Code]) -> Value {
        let form = |i: usize| values.get(i).copied().unwrap_or(Value::ZERO).form();
        let num = |i: usize| values.get(i).copied().unwrap_or(Value::ZERO).number();
        match func {
            Func::EnterTrigger => {
                self.fire_filtered(on, Event::OnTriggerEnter, form(0));
            }
            Func::SetActorFullName => {
                if on != 0 && form(0) != 0 {
                    self.stagecraft.aliases.insert(on, form(0));
                }
            }
            Func::ForceWeather => {
                self.stagecraft.weather = form(0);
                self.effects.push(Effect::Weather);
            }
            Func::ReleaseWeather => {
                self.stagecraft.weather = 0;
                self.effects.push(Effect::Weather);
            }
            Func::DamageObject => _ = self.damage_object(on, num(0)),
            Func::AutoSave => self.effects.push(Effect::Save),
            Func::EnableFastTravel => self.stagecraft.grounded = num(0) == 0.0,
            // `X` et `Y` ne servent qu'à des pièces du décor, que le moteur ne sait pas encore incliner.
            Func::SetAngle | Func::Rotate => {
                let upright = matches!(raw.first(), Some(Code::Word(axis) | Code::Text(axis)) if axis.eq_ignore_ascii_case("z"));
                if upright && let Some(mut at) = self.whereabouts(on) {
                    let turn = num(1).to_radians();
                    at.yaw = if func == Func::Rotate { at.yaw + turn } else { turn };
                    self.displace(on, at);
                }
            }
            Func::SetPos => {
                let axis = match raw.first() {
                    Some(Code::Word(axis) | Code::Text(axis)) => "xyz".find(&axis.to_ascii_lowercase()),
                    _ => None,
                };
                if let (Some(axis), Some(mut at)) = (axis.filter(|&a| a < 3), self.whereabouts(on)) {
                    at.position[axis] = num(1);
                    self.displace(on, at);
                }
            }
            // L'état de l'objet se perd : rien ne s'use ici. L'objet, lui, arrive.
            Func::AddItemHealthPercent => return self.call_things(Func::AddItem, on, values, raw),
            Func::RemoveAllTypedItems => self.take_kind(on, form(0), num(3) as u32, form(4)),
            Func::ResetInventory => self.forget_content(on),
            Func::SetPlayerTagSkill => {
                let code = match raw.first() {
                    Some(Code::Word(name)) => talk::actor_value_code(name),
                    _ => Some(num(0) as u32),
                };
                // La valeur est un nombre de points ajoutés : zéro retire la marque.
                if let Some(code) = code {
                    self.player.tags.retain(|&tag| tag != code);
                    if num(1) != 0.0 {
                        self.player.tags.push(code);
                    }
                    self.refresh_body();
                }
            }
            Func::DispelAllSpells => self.dispel(None),
            Func::Dispel => self.dispel(Some(form(0))),
            _ => return self.unmet(func),
        }
        Value::ZERO
    }

    /// Change quelqu'un de place ou de cap, sur-le-champ.
    fn displace(&mut self, on: u32, at: esm::Standing) {
        match on == self.player_form {
            true => (self.now.here, self.now.player) = (at.place, at.position),
            false => self.post(on, at),
        }
        self.effects.push(Effect::Moved { form: on, at });
    }

    /// Le genre de chaque objet du plugin, au numéro que lui donne le langage de script.
    pub(super) fn kinds_of(esm: &EsmContents) -> HashMap<u32, u32> {
        esm.items.iter().map(|(&form, item)| (form, number_of(item.kind))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Machine {
        let mut m = Machine::load(&EsmContents::default());
        m.item_kinds = HashMap::from([(1, 40), (2, 41), (3, 40)]);
        m
    }

    #[test]
    fn a_worn_reward_still_arrives() {
        let mut m = machine();
        let me = m.player_form();
        m.call_stagecraft(Func::AddItemHealthPercent, me, &[Value::Ref(1), Value::Number(2.0), Value::Number(0.5)], &[]);
        assert_eq!(m.player().inventory.get(&1), Some(&2));
    }

    #[test]
    fn only_the_asked_kind_is_taken_back() {
        let mut m = machine();
        let me = m.player_form();
        for item in [1, 2, 3] {
            m.give(item, 1);
        }
        let zero = Value::Number(0.0);
        m.call_stagecraft(Func::RemoveAllTypedItems, me, &[Value::Ref(0), zero, zero, Value::Number(40.0), Value::Ref(0)], &[]);
        assert_eq!(m.player().inventory.keys().copied().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn a_forced_weather_lasts_until_released() {
        let mut m = machine();
        m.call_stagecraft(Func::ForceWeather, 0, &[Value::Ref(9)], &[]);
        assert_eq!(m.forced_weather(), Some(9));
        m.call_stagecraft(Func::ReleaseWeather, 0, &[], &[]);
        assert_eq!(m.forced_weather(), None);
    }
}
