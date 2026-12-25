//! Les recettes (`RCPE`) et les rayons où elles sont rangées (`RCCT`).
//!
//! Le jeu en compte 105, et ses extensions près de trois cents de plus : le feu de camp, l'établi, la presse à
//! munitions, et les distributeurs de la Sierra Madre, qui n'en sont pas moins des « recettes » à une monnaie.

use super::dialogue::{Condition, parse_conditions};
use super::{string_subrecord, subrecords, u32_at};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Recipe {
    pub name: String,
    /// Une recette que l'on ne connaît pas encore ne se montre pas : c'est une note, le plus souvent.
    pub conditions: Vec<Condition>,
    /// La compétence exigée, par son numéro de valeur d'acteur, et son niveau. Le distributeur n'en a pas.
    pub skill: Option<(u32, u32)>,
    /// L'endroit où elle se fait, et son rayon.
    pub place: u32,
    pub shelf: u32,
    pub needs: Vec<(u32, i32)>,
    pub yields: Vec<(u32, i32)>,
}

impl Recipe {
    pub fn parse(body: &[u8]) -> Option<Self> {
        let mut out = Self { name: string_subrecord(body, b"FULL")?, conditions: parse_conditions(body), ..Self::default() };
        // `RCQY` compte l'objet nommé juste avant lui, ingrédient ou produit.
        let mut made = false;
        for (sig, data) in subrecords(body).filter(|(_, data)| data.len() >= 4) {
            let value = u32_at(data, 0);
            let side = if made { &mut out.yields } else { &mut out.needs };
            match sig {
                b"DATA" if data.len() >= 16 => {
                    out.skill = (value != u32::MAX).then(|| (value, u32_at(data, 4)));
                    (out.place, out.shelf) = (u32_at(data, 8), u32_at(data, 12));
                }
                b"RCIL" => {
                    made = false;
                    out.needs.push((value, 1));
                }
                b"RCOD" => {
                    made = true;
                    out.yields.push((value, 1));
                }
                b"RCQY" => {
                    if let Some(last) = side.last_mut() {
                        last.1 = (value as i32).max(1);
                    }
                }
                _ => {}
            }
        }
        // Un emplacement laissé vide dans l'éditeur ne demande rien.
        out.needs.retain(|&(item, _)| item != 0);
        out.yields.retain(|&(item, _)| item != 0);
        (!out.yields.is_empty()).then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_subrecord(out: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
    }

    #[test]
    fn quantities_go_with_the_item_before_them() {
        let mut body = Vec::new();
        push_subrecord(&mut body, b"FULL", b"Cartouche\0");
        push_subrecord(&mut body, b"DATA", &[39u32, 60, 7, 8].map(u32::to_le_bytes).concat());
        for (sig, value) in [(b"RCIL", 1u32), (b"RCQY", 1), (b"RCIL", 2), (b"RCQY", 12), (b"RCOD", 3), (b"RCQY", 5), (b"RCIL", 0), (b"RCQY", 9)] {
            push_subrecord(&mut body, sig, &value.to_le_bytes());
        }
        let recipe = Recipe::parse(&body).unwrap();
        assert_eq!((recipe.skill, recipe.place, recipe.shelf), (Some((39, 60)), 7, 8));
        assert_eq!(recipe.needs, [(1, 1), (2, 12)]);
        assert_eq!(recipe.yields, [(3, 5)]);
    }

    /// Relevé dans les plugins installés.
    #[test]
    #[ignore]
    fn every_bench_of_the_game_has_its_recipes() {
        let order = super::super::load_order::LoadOrder::find(&crate::vfs::installed_data(), crate::DEFAULT_ESM, true);
        let esm = order.load(None).unwrap();
        let at = |name: &str| {
            let place = esm.forms_by_name[name];
            esm.recipes.values().filter(|r| r.place == place).count()
        };
        for bench in ["campfirerecipes", "workbenchrecipes", "reloadingbenchrecipes", "nvdlc01vendingmachinerecipes"] {
            assert!(at(bench) > 10, "{bench} : {}", at(bench));
            assert!(!esm.names[&esm.forms_by_name[bench]].is_empty());
        }
        for (form, recipe) in &esm.recipes {
            assert!(esm.names.contains_key(&recipe.shelf) || recipe.shelf == 0, "{form:08X}");
            assert!(recipe.skill.is_none_or(|(skill, level)| (32..46).contains(&skill) && level <= 100), "{form:08X} {:?}", recipe.skill);
            for (item, _) in recipe.needs.iter().chain(&recipe.yields) {
                assert!(esm.items.contains_key(item), "{form:08X} : {item:08X}");
            }
        }
    }
}
