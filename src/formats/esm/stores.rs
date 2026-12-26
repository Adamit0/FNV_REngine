//! Ce qui ferme et ce qui contient : serrures, clés, coffres et listes de butin.
//!
//! Le tout tient à part dans un `Arc`, parce que la machine à scripts en a besoin autant que le
//! moteur — `GetLocked`, `Unlock` ou `RemoveAllItems` parlent de la serrure et du contenu d'une
//! référence — et qu'elle ne garde pas de lien vers le plugin.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{f32_at, subrecord, subrecords, u16_at, u32_at, u32_subrecord};

/// Une serrure (`XLOC`) : son niveau et sa clé.
///
/// Sur les 426 du plugin, 420 font vingt octets et 6 en font douze ; le niveau est le premier, la
/// clé les quatre du second mot. 188 n'ont que cinq valeurs — 0, 25, 50, 75, 100 — et 103 valent
/// 255 : celles-là ne se crochètent pas.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Lock {
    pub level: u8,
    /// FormID de la clé qui l'ouvre, ou 0.
    pub key: u32,
}

impl Lock {
    /// Le niveau qui interdit le crochetage.
    pub const KEY_ONLY: u8 = 255;

    pub(super) fn parse(data: &[u8]) -> Self {
        Self {
            // Une serrure tronquée reste fermée à tout le monde plutôt qu'ouverte à tort.
            level: data.first().copied().unwrap_or(Self::KEY_ONLY),
            key: if data.len() >= 8 { u32_at(data, 4) } else { 0 },
        }
    }

    /// La serrure d'un terminal, dont le plugin donne le rang de 0 à 5 et non le niveau.
    pub(super) fn of_rank(rank: u8, key: u32) -> Self {
        Self { level: if rank < 5 { rank * 25 } else { Self::KEY_ONLY }, key }
    }

    pub fn needs_key(self) -> bool {
        self.level == Self::KEY_ONLY
    }

    /// Le rang de difficulté, de 0 (très facile) à 4 (très difficile), et 5 pour une clé.
    pub fn rank(self) -> usize {
        match self.level {
            Self::KEY_ONLY => 5,
            level => (usize::from(level).div_ceil(25)).min(4),
        }
    }
}

/// Une liste de niveau (`LVLI`) telle qu'un tirage la lit.
#[derive(Debug, Clone, Default)]
pub struct LootList {
    /// Niveau requis, objet, quantité.
    pub entries: Vec<(u16, u32, i32)>,
    /// État par entrée (`COED`+8). Les entrées sans état, notamment celles ajoutées par script, sont neuves.
    pub(crate) states: Vec<f32>,
    /// Chances sur cent que la liste ne donne rien (`LVLD`), ou la globale qui les porte (`LVLG`).
    pub chance_none: u8,
    pub chance_global: u32,
    flags: u8,
}

impl LootList {
    /// Prendre parmi toutes les entrées accessibles, et non les seules du plus haut niveau atteint.
    const ALL_LEVELS: u8 = 1;
    /// Tirer une fois par exemplaire demandé au lieu de multiplier un seul tirage.
    const EACH: u8 = 2;
    /// Donner toutes les entrées.
    const USE_ALL: u8 = 4;

    /// Elle donne toutes ses entrées, et non une seule.
    pub fn gives_all(&self) -> bool {
        self.flags & Self::USE_ALL != 0
    }

    pub(super) fn parse(body: &[u8]) -> Self {
        let (mut entries, mut states) = (Vec::new(), Vec::new());
        let mut fields = subrecords(body).peekable();
        while let Some((sig, data)) = fields.next() {
            if sig != b"LVLO" || data.len() < 10 {
                continue;
            }
            // Seul le COED qui suit ce LVLO lui appartient. Une même arme peut figurer à plusieurs états.
            if let Some(&(b"COED", state)) = fields.peek()
                && state.len() >= 12
                && let value = f32_at(state, 8)
                && value > 0.0 && value < 1.0
            {
                states.resize(entries.len(), 1.0);
                states.push(value);
            }
            entries.push((u16_at(data, 0), u32_at(data, 4), i32::from(u16_at(data, 8)).max(1)));
        }
        Self {
            entries,
            states,
            chance_none: subrecord(body, b"LVLD").and_then(|d| d.first().copied()).unwrap_or(0),
            chance_global: u32_subrecord(body, b"LVLG").unwrap_or(0),
            flags: subrecord(body, b"LVLF").and_then(|d| d.first().copied()).unwrap_or(0),
        }
    }
}

/// Les serrures, les coffres et les propriétaires du plugin.
#[derive(Debug, Clone, Default)]
pub struct Stores {
    /// Serrure de chaque référence posée.
    pub locks: HashMap<u32, Lock>,
    /// Contenu d'origine de chaque coffre (`CONT`), par objet de base : objet ou liste, quantité.
    pub containers: HashMap<u32, Vec<(u32, i32)>>,
    /// L'objet de base de chaque coffre posé.
    pub placed: HashMap<u32, u32>,
    pub lists: HashMap<u32, LootList>,
    /// À qui appartient une référence (`XOWN`) : un personnage ou une faction.
    pub owners: HashMap<u32, u32>,
    /// La cellule dont une référence tient son propriétaire, quand elle n'en déclare pas : louer une
    /// chambre (`SetCellOwnership`) donne d'un coup tout ce qu'elle contient.
    pub owned_cells: HashMap<u32, u32>,
    /// Les portes ouvertes au départ (`XACT`, bit 3).
    pub open: HashSet<u32>,
    /// Les notes (`NOTE`) ne se rangent pas dans le sac comme le reste.
    pub notes: HashSet<u32>,
}

impl Stores {
    /// Tire le contenu d'un coffre pour un joueur de niveau `level`.
    ///
    /// `draw` rend un nombre au hasard. Le jeu fait ce tirage une fois, à la première ouverture :
    /// c'est à l'appelant de garder le résultat.
    pub fn fill(&self, items: &[(u32, i32)], level: u16, draw: &mut dyn FnMut() -> u32) -> BTreeMap<u32, i32> {
        self.fill_with(items, level, draw, |_, _, _| {})
    }

    /// Le même tirage, avec l'état de chaque lot avant le regroupement par objet.
    pub(crate) fn fill_with(
        &self, items: &[(u32, i32)], level: u16, draw: &mut dyn FnMut() -> u32, mut picked: impl FnMut(u32, i32, f32),
    ) -> BTreeMap<u32, i32> {
        let mut found = BTreeMap::new();
        for &(item, count) in items {
            self.draw_into((item, count, 1.0), level, 0, draw, &mut |item, n, state| {
                *found.entry(item).or_insert(0) += n;
                picked(item, n, state);
            });
        }
        found.retain(|_, count| *count > 0);
        found
    }

    fn draw_into(
        &self,
        (item, count, state): (u32, i32, f32),
        level: u16,
        depth: usize,
        draw: &mut dyn FnMut() -> u32,
        add: &mut dyn FnMut(u32, i32, f32),
    ) {
        /// Les listes s'imbriquent sur trois ou quatre étages ; au-delà, c'est un cycle.
        const MAX_DEPTH: usize = 8;

        let Some(list) = self.lists.get(&item) else {
            add(item, count.max(1), state);
            return;
        };
        if depth >= MAX_DEPTH {
            return;
        }
        let (turns, each) = match list.flags & LootList::EACH != 0 {
            true => (count.clamp(1, 100), 1),
            false => (1, count.max(1)),
        };
        let within: Vec<_> = list.entries.iter().enumerate().filter(|(_, e)| e.0 <= level).collect();
        let top = within.iter().map(|(_, e)| e.0).max().unwrap_or(0);
        let open: Vec<_> = within
            .into_iter()
            .filter(|(_, e)| list.flags & (LootList::ALL_LEVELS | LootList::USE_ALL) != 0 || e.0 == top)
            .collect();
        if open.is_empty() {
            return;
        }
        for _ in 0..turns {
            if draw() % 100 < u32::from(list.chance_none) {
                continue;
            }
            let picked = match list.flags & LootList::USE_ALL != 0 {
                true => &open[..],
                false => {
                    let i = draw() as usize % open.len();
                    &open[i..=i]
                }
            };
            for &(rank, &(_, item, n)) in picked {
                let state = list.states.get(rank).copied().unwrap_or(1.0);
                self.draw_into((item, n * each, state), level, depth + 1, draw, add);
            }
        }
    }
}

/// Le contenu d'un record (`CNTO`) : objet ou liste, puis quantité.
pub(super) fn contents_of(body: &[u8]) -> Vec<(u32, i32)> {
    subrecords(body)
        .filter(|&(sig, data)| sig == b"CNTO" && data.len() >= 8)
        .map(|(_, data)| (u32_at(data, 0), (u32_at(data, 4) as i32).max(1)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_has_a_rank_and_a_key() {
        let mut data = [0u8; 20];
        data[..8].copy_from_slice(&[0x19, 0x2f, 0x1d, 3, 0x2a, 0, 0, 0]);
        let lock = Lock::parse(&data);
        assert_eq!((lock.level, lock.key, lock.rank()), (25, 42, 1));
        assert!(Lock::parse(&[]).needs_key(), "une serrure tronquée reste fermée");
        let ranks = [0, 25, 50, 75, 100, 255].map(|level| Lock { level, key: 0 }.rank());
        assert_eq!(ranks, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn each_lot_keeps_its_own_condition_through_nested_lists() {
        let mut body = Vec::new();
        let mut field = |tag: &[u8; 4], data: &[u8]| {
            body.extend(tag);
            body.extend((data.len() as u16).to_le_bytes());
            body.extend(data);
        };
        field(b"LVLF", &[LootList::USE_ALL]);
        for (level, state) in [(8, Some(0.9f32)), (1, Some(0.3)), (1, None), (1, Some(f32::NAN)), (1, Some(0.4))] {
            field(b"LVLO", &[level, 0, 0, 0, 7, 0, 0, 0, 1, 0, 0, 0]);
            if let Some(state) = state {
                field(b"COED", &[0u8; 8].into_iter().chain(state.to_le_bytes()).collect::<Vec<_>>());
            }
        }
        field(b"LVLO", &[]);
        field(b"COED", &[0; 4]);
        let mut stores = Stores::default();
        stores.lists.insert(1, LootList::parse(&body));
        stores.lists.entry(2).or_default().entries.push((1, 1, 2));
        let mut lots = Vec::new();
        let mut calls = 0;
        let items = stores.fill_with(&[(2, 1)], 1, &mut || { calls += 1; 0 }, |id, n, state| lots.push((id, n, state)));
        assert_eq!(items, BTreeMap::from([(7, 8)]));
        assert_eq!(lots, [(7, 2, 0.3), (7, 2, 1.0), (7, 2, 1.0), (7, 2, 0.4)]);
        assert_eq!(calls, 3);
    }

    #[test]
    fn a_loot_list_obeys_its_level_its_flags_and_its_chance() {
        let list = |entries: &[(u16, u32, i32)], chance_none, flags| LootList {
            entries: entries.to_vec(),
            states: Vec::new(),
            chance_none,
            chance_global: 0,
            flags,
        };
        let mut stores = Stores::default();
        stores.lists.insert(1, list(&[(1, 10, 1), (5, 11, 1), (20, 12, 1)], 0, 0));
        stores.lists.insert(2, list(&[(1, 10, 2), (1, 11, 3)], 0, LootList::USE_ALL));
        stores.lists.insert(3, list(&[(1, 10, 1)], 100, 0));
        stores.lists.insert(4, list(&[(1, 4, 1)], 0, 0));
        stores.lists.insert(5, list(&[(1, 10, 1), (1, 11, 1)], 0, LootList::EACH));
        let mut n = 0;
        let mut draw = || {
            n += 1;
            n
        };
        let mut open = |item, count, level| stores.fill(&[(item, count)], level, &mut draw);
        assert_eq!(open(99, 4, 1), BTreeMap::from([(99, 4)]), "un objet simple");
        assert_eq!(open(1, 1, 6), BTreeMap::from([(11, 1)]), "le plus haut niveau atteint");
        assert_eq!(open(2, 2, 1), BTreeMap::from([(10, 4), (11, 6)]), "toutes les entrées");
        assert!(open(3, 1, 1).is_empty(), "une liste vide à coup sûr");
        assert!(open(4, 1, 1).is_empty(), "une liste qui se cite");
        assert_eq!(open(5, 10, 1).values().sum::<i32>(), 10, "un tirage par exemplaire");
    }
}
