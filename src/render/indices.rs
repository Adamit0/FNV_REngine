//! Une même grille peut servir à plusieurs blocs de terrain, même si les hauteurs,
//! les normales et les textures diffèrent. Seuls leurs indices sont partagés.

use std::sync::Arc;

// Huit modèles au plus, chacun de la taille d'un bloc de 4 × 4 cellules
// (32 × 32 carrés par cellule, six indices par carré), soit 3 Mio en tout.
const MAX_PATTERNS: usize = 8;
const MAX_INDICES: usize = 4 * 4 * 32 * 32 * 6;

pub(super) struct Pattern<T> {
    indices: Box<[u32]>,
    buffer: Arc<T>,
}

pub(super) fn ground_buffer<T>(
    patterns: &mut Vec<Pattern<T>>,
    indices: Vec<u32>,
    create: impl FnOnce(&[u32]) -> T,
) -> Arc<T> {
    // Chaque passe dessine 0..num_indices, ombres comprises. Un bloc plus court peut
    // donc prendre le début d'un plus long si TOUS les indices qu'il lit concordent.
    if let Some(p) = patterns.iter().find(|p| p.indices.starts_with(&indices)) {
        return p.buffer.clone();
    }

    let buffer = Arc::new(create(&indices));
    if indices.len() <= MAX_INDICES {
        // Prolonger un modèle ne modifie jamais les lots qui l'utilisent déjà.
        let shorter = patterns.iter().position(|p| indices.starts_with(&p.indices));
        if let Some(i) = shorter {
            patterns[i] = Pattern { indices: indices.into_boxed_slice(), buffer: buffer.clone() };
        } else if patterns.len() < MAX_PATTERNS {
            patterns.push(Pattern { indices: indices.into_boxed_slice(), buffer: buffer.clone() });
        }
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_only_share_the_indices_they_draw() {
        let mut patterns = Vec::new();
        let short = ground_buffer(&mut patterns, vec![0, 1, 3], <[u32]>::to_vec);
        let long = ground_buffer(&mut patterns, vec![0, 1, 3, 1, 4, 3], <[u32]>::to_vec);
        assert_eq!(patterns.len(), 1);
        assert_eq!(&**short, &[0, 1, 3]);
        for n in [3, 6] {
            let hit = ground_buffer(&mut patterns, long[..n].to_vec(), |_| panic!("double envoi"));
            assert!(Arc::ptr_eq(&hit, &long));
        }
        let other = ground_buffer(&mut patterns, vec![0, 1, 3, 1, 4, 2], <[u32]>::to_vec);
        assert!(!Arc::ptr_eq(&other, &long));
        patterns.clear();
        assert_eq!(Arc::strong_count(&long), 1);
    }

    #[test]
    fn large_or_unusual_grids_still_get_their_buffer() {
        let mut patterns = Vec::new();
        let large = ground_buffer(&mut patterns, vec![0; MAX_INDICES + 1], |v| v.len());
        assert_eq!(*large, MAX_INDICES + 1);
        assert!(patterns.is_empty());
        for n in 0..=MAX_PATTERNS {
            let b = ground_buffer(&mut patterns, vec![0, 1, n as u32], |_| n);
            assert_eq!(*b, n);
        }
        assert_eq!(patterns.len(), MAX_PATTERNS);
    }
}
