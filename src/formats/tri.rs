//! Les expressions d'un visage FaceGen (FRTRI003). Une bouche ouverte déplace
//! les sommets du maillage. Une paupière fermée en remplace quelques-uns par
//! d'autres sommets, auxquels le .egm donne aussi la forme propre au personnage.

use std::sync::Arc;

type Point = [f32; 3];

#[derive(Debug, Clone)]
pub struct Morph {
    pub name: String,
    /// Les déplacements complets sont les mêmes pour tous les porteurs d'une tête.
    pub deltas: Arc<[(u32, Point)]>,
}

struct Modifier {
    name: String,
    indices: Vec<u32>,
}

pub struct Tri {
    count: usize,
    vertices: Vec<Point>,
    morphs: Vec<Morph>,
    modifiers: Vec<Modifier>,
}

impl Tri {
    /// Les deux sortes de morphes deviennent des déplacements à ajouter à la
    /// forme de repos. Faire la différence après avoir appliqué le .egm aux
    /// deux positions évite que toutes les paupières se ferment au même endroit.
    pub fn fit(&self, count: usize, shape: impl FnOnce(&mut [Point])) -> Option<Vec<Morph>> {
        if count != self.count {
            return None;
        }
        let mut morphs = self.morphs.clone();
        if !self.modifiers.is_empty() {
            let mut vertices = self.vertices.clone();
            shape(&mut vertices);
            let (base, extra) = vertices.split_at(self.count);
            let mut target = extra.iter();
            for m in &self.modifiers {
                let deltas = m
                    .indices
                    .iter()
                    .zip(&mut target)
                    .map(|(&index, end)| {
                        let start = base[index as usize];
                        let delta: Point = std::array::from_fn(|k| end[k] - start[k]);
                        delta.into_iter().all(f32::is_finite).then_some((index, delta))
                    })
                    .collect::<Option<_>>()?;
                morphs.push(Morph { name: m.name.clone(), deltas });
            }
        }
        Some(morphs)
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }

    fn count(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize)
    }

    fn name(&mut self) -> Option<String> {
        let n = self.count()?;
        let raw = self.take(n)?;
        let name = std::str::from_utf8(raw.strip_suffix(&[0]).unwrap_or(raw)).ok()?;
        (!name.is_empty()).then(|| name.to_string())
    }
}

/// Vérifier chaque plage avant toute allocation. La comparaison avec le
/// nombre de sommets du NIF se fait à l'essayage de chaque sous-maillage.
pub fn parse(bytes: &[u8]) -> Option<Tri> {
    let mut r = Reader(bytes);
    if r.take(8)? != b"FRTRI003" {
        return None;
    }
    let count = r.count()?;
    if count == 0 {
        return None;
    }
    let triangles = r.count()?;
    let quads = r.count()?;
    r.take(8)?;
    let uv = r.count()?;
    let textured = match r.count()? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let full = r.count()?;
    let partial = r.count()?;
    let extra = r.count()?;
    r.take(16)?;

    let mut vertices = Vec::new();
    for bytes in r.take(count.checked_add(extra)?.checked_mul(12)?)?.as_chunks::<12>().0 {
        let point = std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()));
        if !point.into_iter().all(f32::is_finite) {
            return None;
        }
        vertices.push(point);
    }
    // Le NIF fournit déjà les triangles et les coordonnées de texture.
    let faces = triangles.checked_mul(12)?.checked_add(quads.checked_mul(16)?)?;
    r.take(faces)?;
    r.take(uv.checked_mul(8)?)?;
    if textured {
        r.take(faces)?;
    }

    let mut morphs = Vec::new();
    for _ in 0..full {
        let name = r.name()?;
        let scale = f32::from_le_bytes(r.take(4)?.try_into().ok()?);
        if !(scale * 32768.).is_finite() {
            return None;
        }
        let mut deltas = Vec::new();
        for (i, b) in r.take(count.checked_mul(6)?)?.as_chunks::<6>().0.iter().enumerate() {
            let delta = std::array::from_fn(|k| i16::from_le_bytes([b[2 * k], b[2 * k + 1]]) as f32 * scale);
            if delta != [0.; 3] {
                deltas.push((i as u32, delta));
            }
        }
        morphs.push(Morph { name, deltas: deltas.into() });
    }

    let mut remaining = extra;
    let mut modifiers = Vec::new();
    for _ in 0..partial {
        let name = r.name()?;
        let size = r.count()?;
        remaining = remaining.checked_sub(size)?;
        let mut indices = Vec::new();
        for _ in 0..size {
            let i = r.count()?;
            if i >= count {
                return None;
            }
            indices.push(i as u32);
        }
        modifiers.push(Modifier { name, indices });
    }
    (remaining == 0).then_some(Tri { count, vertices, morphs, modifiers })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Vec<u8> {
        let mut b = b"FRTRI003".to_vec();
        for v in [2u32, 1, 1, 0, 0, 2, 1, 1, 2, 2, 0, 0, 0, 0] {
            b.extend(v.to_le_bytes());
        }
        for x in [10f32, 20., 22., 8.] {
            b.extend(x.to_le_bytes());
            b.extend([0; 8]);
        }
        b.extend([0; 2 * (12 + 16) + 16]);
        b.extend(b"\x04\0\0\0Aah\0");
        b.extend(0.5f32.to_le_bytes());
        b.extend((-3i16).to_le_bytes());
        b.extend([0; 10]);
        for (name, v) in [("BlinkLeft", 1u32), ("BlinkRight", 0)] {
            b.extend((name.len() as u32).to_le_bytes());
            b.extend(name.as_bytes());
            b.extend(1u32.to_le_bytes());
            b.extend(v.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_modifier_uses_its_own_replacements_and_the_actors_shape() {
        let t = parse(&example()).unwrap();
        let shapes = t
            .fit(2, |p| {
                p[1][0] += 1.;
                p[2][0] += 3.;
            })
            .unwrap();
        assert_eq!(shapes[0].name, "Aah");
        assert_eq!(&*shapes[0].deltas, &[(0, [-1.5, 0., 0.])]);
        assert_eq!(&*shapes[1].deltas, &[(1, [4., 0., 0.])]);
        assert_eq!(&*shapes[2].deltas, &[(0, [-2., 0., 0.])]);
        assert_eq!(t.fit(2, |_| {}).unwrap()[1].deltas[0].1[0], 2., "la base n'a pas bougé");
    }

    #[test]
    fn a_bad_table_is_rejected_before_it_reaches_the_model() {
        let b = example();
        assert!(parse(&b).unwrap().fit(1, |_| panic!("autre maillage")).is_none());
        assert!(parse(&b).unwrap().fit(2, |p| p[2][0] = f32::INFINITY).is_none());
        for end in 0..b.len() {
            assert!(parse(&b[..end]).is_none());
        }
        for i in [0, 8, 12, 32, 36, 40, 44, 64, b.len() - 4] {
            let mut bad = b.clone();
            bad[i..i + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert!(parse(&bad).is_none(), "champ {i}");
        }
    }
}
