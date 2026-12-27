//! La régie : ce que le jeu fait paraître et disparaître.
//!
//! Une référence peut être éteinte au départ (bit 11 de son en-tête), et suivre une autre
//! référence, son *parent* (`XESP`) : allumée quand il l'est, ou justement quand il ne l'est pas.
//! C'est ainsi qu'un seul `Enable` sur un marqueur invisible dresse un campement entier, et que la
//! Station Charlie d'après l'attaque prend la place de celle d'avant.
//!
//! Le bit de l'enfant ne suffit pas à dire s'il se montre : sur 2 484 objets qui ont un parent,
//! 1 115 ne portent aucun bit alors que leur parent, lui, est éteint. Les afficher superposait les
//! deux états d'un même endroit.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{subrecord, u32_at, EsmContents, INITIALLY_DISABLED};

/// Une chaîne de parents plus longue que ça est une boucle.
const DEPTH: usize = 16;

/// Qui se montre au départ, et qui suit qui.
#[derive(Debug, Default, Clone)]
pub struct Stage {
    /// Éteints au départ, leur parent compris dans le calcul.
    dormant: HashSet<u32>,
    /// Ceux qui suivent chaque parent, et s'ils font l'inverse de lui.
    followers: HashMap<u32, Vec<(u32, bool)>>,
    /// Le parent de chacun.
    parents: HashMap<u32, u32>,
    /// Ceux dont un script peut changer la visibilité, ou la place.
    movable: HashSet<u32>,
}

impl Stage {
    pub fn is_dormant(&self, form: u32) -> bool {
        self.dormant.contains(&form)
    }

    /// Des références nées éteintes, qu'un script allumera.
    pub(crate) fn add_dormant(&mut self, forms: impl Iterator<Item = u32> + Clone) {
        self.dormant.extend(forms.clone());
        self.movable.extend(forms);
    }

    /// Des références qu'autre chose que les scripts fera disparaître.
    pub(crate) fn add_movable(&mut self, forms: impl Iterator<Item = u32>) {
        self.movable.extend(forms);
    }

    /// Cette référence peut-elle paraître ou disparaître en cours de partie ?
    pub fn is_movable(&self, form: u32) -> bool {
        self.movable.contains(&form)
    }

    /// Les références qui suivent celle-ci, et si elles font l'inverse d'elle.
    pub fn followers(&self, form: u32) -> &[(u32, bool)] {
        self.followers.get(&form).map_or(&[], Vec::as_slice)
    }

    /// `GetParentRef` : la référence que celle-ci suit, ou 0.
    pub fn parent(&self, form: u32) -> u32 {
        self.parents.get(&form).copied().unwrap_or(0)
    }

    /// Tous les couples (parent, enfant, inverse).
    pub fn ties(&self) -> impl Iterator<Item = (u32, u32, bool)> + '_ {
        self.followers.iter().flat_map(|(&parent, list)| list.iter().map(move |&(form, opposite)| (parent, form, opposite)))
    }

    #[cfg(test)]
    pub fn sample(dormant: &[u32], ties: &[(u32, u32, bool)]) -> Self {
        let mut stage = Self { dormant: dormant.iter().copied().collect(), ..Self::default() };
        for &(parent, form, opposite) in ties {
            stage.followers.entry(parent).or_default().push((form, opposite));
            stage.parents.insert(form, parent);
            stage.movable.extend([parent, form]);
        }
        stage.movable.extend(dormant);
        stage
    }
}

/// Ce que la lecture du plugin relève au passage, avant que tous les noms soient connus.
#[derive(Default)]
pub(super) struct Notes {
    parents: HashMap<u32, (u32, bool)>,
    off: HashSet<u32>,
    /// `Untel.Enable`, par identifiant d'éditeur en minuscules.
    named: HashSet<String>,
    /// Les scripts qui s'éteignent ou s'allument eux-mêmes, et ceux qui en commandent un autre :
    /// ces derniers passent souvent par la référence liée à leur porteur.
    own: HashSet<u32>,
    relays: HashSet<u32>,
}

impl Notes {
    pub(super) fn reference(&mut self, form: u32, body: &[u8], flags: u32) {
        if flags & INITIALLY_DISABLED != 0 {
            self.off.insert(form);
        }
        if let Some(tie) = subrecord(body, b"XESP").filter(|d| d.len() >= 5) {
            self.parents.insert(form, (u32_at(tie, 0), tie[4] & 1 != 0));
        }
    }

    pub(super) fn script(&mut self, form: u32, lines: &[&str]) {
        for &line in lines {
            for word in line.split(|c: char| c.is_whitespace() || matches!(c, ',' | '"' | '(' | ')')) {
                let (on, verb) = word.rsplit_once('.').unwrap_or(("", word));
                if !matches!(verb, "enable" | "disable" | "markfordelete" | "moveto" | "setpos" | "setangle" | "rotate") {
                    continue;
                }
                match on {
                    "" => {
                        self.own.insert(form);
                    }
                    on => {
                        self.named.insert(on.to_string());
                        self.relays.insert(form);
                    }
                }
            }
        }
    }

    /// Est-elle allumée au départ ? Son propre bit l'emporte : quinze références le portent alors
    /// que leur parent est allumé.
    fn is_lit(&self, form: u32, depth: usize) -> bool {
        !self.off.contains(&form)
            && self
                .parents
                .get(&form)
                .is_none_or(|&(parent, opposite)| depth == 0 || self.is_lit(parent, depth - 1) != opposite)
    }

    /// Reporte l'état de départ sur les références lues, et range la régie dans `out`.
    pub(super) fn settle(self, out: &mut EsmContents) {
        let mut stage = Stage::default();
        for (&form, &(parent, opposite)) in &self.parents {
            stage.followers.entry(parent).or_default().push((form, opposite));
            stage.parents.insert(form, parent);
        }
        // Le même ordre à chaque lancement.
        for list in stage.followers.values_mut() {
            list.sort_unstable();
        }
        let concerned = self.off.iter().chain(self.parents.keys());
        stage.dormant = concerned.copied().filter(|&form| !self.is_lit(form, DEPTH)).collect();
        stage.movable.extend(self.off.iter().chain(self.parents.keys()));
        stage.movable.extend(self.parents.values().map(|&(parent, _)| parent));
        stage.movable.extend(self.named.iter().filter_map(|name| out.forms_by_name.get(name)));

        stage.movable.extend(out.vistas.forms());

        let scripts = &out.object_scripts;
        let inside = out.interiors.values_mut().flat_map(|c| c.references.iter_mut().chain(&mut c.actors));
        for reference in out.references.iter_mut().chain(&mut out.actor_refs).chain(inside) {
            reference.initially_disabled = stage.dormant.contains(&reference.form_id);
            if let Some(script) = scripts.get(&reference.base_id) {
                if self.own.contains(script) {
                    stage.movable.insert(reference.form_id);
                }
                if reference.linked != 0 && self.relays.contains(script) {
                    stage.movable.insert(reference.linked);
                }
            }
        }
        let actors = out.actor_refs.iter().chain(out.interiors.values().flat_map(|c| &c.actors));
        out.disabled_actors.extend(actors.filter(|r| r.initially_disabled).map(|r| r.form_id));
        out.disabled_actors.sort_unstable();
        out.disabled_actors.dedup();
        out.stage = Arc::new(stage);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::script_lines;

    #[test]
    fn a_script_says_whom_it_shows_and_hides() {
        let mut notes = Notes::default();
        let mut text = "begin onactivate\n  if (GateRef.Disable) ; Autre.Enable\n  disable\nend".to_owned();
        notes.script(1, &script_lines(&mut text));
        let mut text = "set enabled to 1\nMarkerREF.enable\nCampREF.MarkForDelete".to_owned();
        notes.script(2, &script_lines(&mut text));
        assert_eq!(notes.named, ["gateref", "markerref", "campref"].map(String::from).into());
        assert_eq!((notes.own, notes.relays), ([1].into(), [1, 2].into()));
    }

    #[test]
    fn a_child_starts_as_its_parent_does() {
        let notes = Notes {
            off: [1, 5].into(),
            parents: [(2, (1, false)), (3, (1, true)), (4, (2, true)), (5, (3, false)), (6, (7, false)), (7, (6, false))].into(),
            ..Default::default()
        };
        let lit: Vec<u32> = (1..=7).filter(|&form| notes.is_lit(form, DEPTH)).collect();
        // 5 garde son propre bit ; 6 et 7 se suivent l'un l'autre, sans que rien ne les éteigne.
        assert_eq!(lit, [3, 4, 6, 7]);
    }

    /// Les deux états d'un même lieu ne se montrent pas ensemble.
    #[test]
    #[ignore]
    fn the_game_starts_with_one_state_of_each_place() {
        let esm = crate::formats::esm::load(&crate::vfs::installed_data().join(crate::DEFAULT_ESM)).unwrap();
        let ties: Vec<_> = esm.stage.ties().collect();
        assert_eq!(ties.len(), 3315);
        let off = ties.iter().filter(|(_, form, _)| esm.stage.is_dormant(*form)).count();
        println!("{} éteintes, {off} par leur parent, {} mobiles", esm.stage.dormant.len(), esm.stage.movable.len());
        // La station Charlie détruite attend son heure.
        let ruined = esm.interiors.values().find(|c| c.editor_id == "RSCharlieNVDESTROYED");
        assert!(ruined.is_some());
        for (parent, form, opposite) in ties {
            if esm.stage.is_dormant(form) == (esm.stage.is_dormant(parent) != opposite) {
                continue;
            }
            assert!(esm.stage.is_dormant(form), "{form:08X} se montre malgré {parent:08X}");
        }
    }
}
