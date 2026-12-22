//! Les listes d'objets (`FLST`), et ce que les scripts y ajoutent.
//!
//! Les DLC ne réécrivent que 21 listes du jeu. Dans les autres, chacun verse ses armes et ses tenues
//! à sa première seconde, par `AddFormToFormList` : 616 appels, contre 35 dans le jeu seul. Sans
//! eux, le tomahawk de Zion ne compterait pas pour l'aptitude Cow-boy.
//!
//! Le script retient qu'il l'a fait dans une variable, que la partie enregistre : les ajouts
//! s'enregistrent donc aussi, à part de ce que dit le plugin.
use std::collections::HashMap;

/// Ce qui s'ajoute à chaque liste, tel que la partie l'enregistre.
pub(super) type Added = HashMap<u32, Vec<u32>>;

#[derive(Default)]
pub(super) struct FormLists {
    given: HashMap<u32, Vec<u32>>,
    pub(super) added: Added,
}

impl FormLists {
    pub(super) fn new(given: &HashMap<u32, Vec<u32>>) -> Self {
        Self { given: given.clone(), added: Added::new() }
    }

    pub(super) fn contains(&self, list: u32, form: u32) -> bool {
        [&self.given, &self.added].iter().any(|lists| lists.get(&list).is_some_and(|l| l.contains(&form)))
    }

    /// Ajoute un objet, une seule fois. Un nom que le liage n'a pas trouvé vaut 0, et ne compte pas.
    pub(super) fn add(&mut self, list: u32, form: u32) {
        if self.given.contains_key(&list) && form != 0 && !self.contains(list, form) {
            self.added.entry(list).or_default().push(form);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_added_form_counts_once_and_only_in_a_known_list() {
        let mut lists = FormLists::new(&HashMap::from([(1, vec![10])]));
        for (list, form) in [(1, 20), (1, 20), (1, 10), (1, 0), (2, 20)] {
            lists.add(list, form);
        }
        assert!(lists.contains(1, 10) && lists.contains(1, 20) && !lists.contains(2, 20));
        assert_eq!(lists.added, HashMap::from([(1, vec![20])]));
    }
}
