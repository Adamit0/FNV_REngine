//! Fichiers de croissance SpeedTree (`.spt`).
//!
//! Un `.spt` ne contient aucun maillage : c'est la **recette** d'un arbre. Une suite d'étiquettes
//! numérotées donne la taille, l'écorce, les niveaux de branches (combien, où, quel angle, quelle
//! longueur, en courbes de Bézier) et les rameaux à poser au bout. Le jeu d'origine la confiait à
//! la bibliothèque SpeedTree ; ici, `render::trees` la fait pousser.
//!
//! Fallout New Vegas en livre dix et n'en pose que trois. Tous se lisent de la même façon.

/// Une grandeur qui varie le long du parent : `bas + (haut - bas) × profil(t) ± écart`.
#[derive(Debug, Clone, Default)]
pub struct Curve {
    pub low: f32,
    pub high: f32,
    pub spread: f32,
    profile: Vec<[f32; 2]>,
}

/// Points tirés de chaque tronçon de Bézier. Les profils sont doux, seize suffisent.
const STEPS: usize = 16;

impl Curve {
    fn parse(text: &str) -> Option<Self> {
        let mut words = text
            .strip_prefix("BezierSpline")?
            .split(|c: char| c.is_whitespace() || c == '{' || c == '}')
            .filter(|word| !word.is_empty())
            .map(|word| word.parse::<f32>().ok().filter(|v| v.is_finite()));
        let mut next = || words.next().flatten();
        let mut curve = Self { low: next()?, high: next()?, spread: next()?, profile: Vec::new() };
        let count = next()? as usize;
        if !(2..=64).contains(&count) {
            return None;
        }
        // Chaque point porte sa tangente et le poids de sa poignée.
        let mut points = Vec::with_capacity(count);
        for _ in 0..count {
            points.push([next()?, next()?, next()?, next()?, next()?]);
        }
        for pair in points.windows(2) {
            let ([ax, ay, atx, aty, aw], [bx, by, btx, bty, bw]) = (pair[0], pair[1]);
            let handles = [[ax, ay], [ax + atx * aw, ay + aty * aw], [bx - btx * bw, by - bty * bw], [bx, by]];
            for step in 0..=STEPS {
                let u = step as f32 / STEPS as f32;
                let v = 1.0 - u;
                let weights = [v * v * v, 3.0 * u * v * v, 3.0 * u * u * v, u * u * u];
                let at = |axis: usize| (0..4).map(|i| weights[i] * handles[i][axis]).sum::<f32>();
                // Une poignée trop longue ferait reculer la courbe : on la lit de gauche à droite.
                let x = at(0).max(curve.profile.last().map_or(f32::MIN, |p| p[0]));
                curve.profile.push([x, at(1)]);
            }
        }
        Some(curve)
    }

    /// Le profil seul, entre 0 et 1 pour l'essentiel.
    pub fn profile(&self, t: f32) -> f32 {
        let after = self.profile.partition_point(|p| p[0] < t);
        match (after.checked_sub(1).map(|i| self.profile[i]), self.profile.get(after)) {
            (Some([ax, ay]), Some(&[bx, by])) if bx > ax => ay + (by - ay) * (t - ax) / (bx - ax),
            (Some(p), _) => p[1],
            (None, Some(p)) => p[1],
            (None, None) => 0.0,
        }
    }

    /// La valeur en `t`, `chance` (de -1 à 1) plaçant dans l'écart permis.
    pub fn at(&self, t: f32, chance: f32) -> f32 {
        self.low + (self.high - self.low) * self.profile(t) + self.spread * chance
    }
}

/// Un niveau de branches : 0 pour le tronc, le dernier pour les points d'attache des rameaux.
/// Longueurs et rayons sont des fractions de la taille de l'arbre.
#[derive(Debug, Clone, Default)]
pub struct Level {
    pub disturbance: Curve,
    pub gravity: Curve,
    pub length: Curve,
    pub radius: Curve,
    /// Affinement du pied à la pointe.
    pub taper: Curve,
    /// Angle de départ avec le parent, en degrés.
    pub angle: Curve,
    pub segments: u32,
    /// Portion de la branche qui porte le niveau suivant, et nombre d'enfants par taille d'arbre.
    pub first: f32,
    pub last: f32,
    pub frequency: f32,
}

/// Une image de rameau : son point d'attache et sa taille (fractions), son rectangle dans la
/// texture commune (haut droit, haut gauche, bas gauche, bas droit).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Leaf {
    pub origin: [f32; 2],
    pub size: [f32; 2],
    pub corners: [[f32; 2]; 4],
}

#[derive(Debug, Clone, Default)]
pub struct Recipe {
    pub bark: String,
    pub size: f32,
    pub seed: u32,
    pub levels: Vec<Level>,
    pub leaves: Vec<Leaf>,
    /// Écart minimal entre deux rameaux, en fraction de leur taille.
    pub spacing: f32,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let part = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(part)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn f32(&mut self) -> Option<f32> {
        self.u32().map(f32::from_bits).filter(|v| v.is_finite())
    }

    fn text(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        Some(String::from_utf8_lossy(self.take(len)?).into_owned())
    }

    fn curve(&mut self) -> Option<Curve> {
        Curve::parse(&self.text()?)
    }
}

/// Les coordonnées de texture sont après des sections qu'on ne lit pas (éclairage, vent, frondes).
/// Leur étiquette, l'ouverture de section et le nombre de rameaux la désignent sans ambiguïté.
fn corners(bytes: &[u8], count: usize) -> Option<Vec<[[f32; 2]; 4]>> {
    let mark: Vec<u8> = [10000, 10002, count as u32].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
    let at = bytes.windows(mark.len()).position(|window| window == mark)? + mark.len();
    let mut reader = Reader { bytes, at };
    (0..count)
        .map(|_| {
            let mut quad = [[0.0; 2]; 4];
            for corner in &mut quad {
                *corner = [reader.f32()?, reader.f32()?];
            }
            Some(quad)
        })
        .collect()
}

/// Lit la recette. `None` si le fichier n'a pas la forme attendue.
pub fn parse(bytes: &[u8]) -> Option<Recipe> {
    let mut reader = Reader { bytes, at: 0 };
    let mut tree = Recipe::default();
    if reader.u32()? != 1000 || !reader.text()?.starts_with("__IdvSpt") {
        return None;
    }
    loop {
        let tag = reader.u32()?;
        if (6000..=6017).contains(&tag) && tree.levels.is_empty() {
            return None;
        }
        match tag {
            2000 => tree.bark = reader.text()?,
            2005 => tree.seed = reader.u32()?,
            2006 => tree.size = reader.f32()?,
            1016 => tree.levels.push(Level::default()),
            6000 => tree.levels.last_mut()?.disturbance = reader.curve()?,
            6001 => tree.levels.last_mut()?.gravity = reader.curve()?,
            6004 => tree.levels.last_mut()?.length = reader.curve()?,
            6005 => tree.levels.last_mut()?.radius = reader.curve()?,
            6006 => tree.levels.last_mut()?.taper = reader.curve()?,
            6007 => tree.levels.last_mut()?.angle = reader.curve()?,
            // Souplesse au vent et profil : notre vent a le sien.
            6002 | 6003 | 6017 => _ = reader.text()?,
            6009 => tree.levels.last_mut()?.segments = reader.u32()?,
            6010 => tree.levels.last_mut()?.first = reader.f32()?,
            6011 => tree.levels.last_mut()?.last = reader.f32()?,
            6012 => tree.levels.last_mut()?.frequency = reader.f32()?,
            1007 => tree.leaves.push(Leaf::default()),
            4004 => tree.leaves.last_mut()?.origin = [reader.f32()?, reader.f32()?, reader.f32()?][..2].try_into().ok()?,
            4005 => tree.leaves.last_mut()?.size = [reader.f32()?, reader.f32()?, reader.f32()?][..2].try_into().ok()?,
            3007 => tree.spacing = reader.f32()?,
            // Fin des branches et des rameaux.
            1005 => break,
            1000..=1005 | 1007..=1010 | 1015 | 1017 => {}
            2002 | 3003 | 3006 | 3009 | 4000 | 6015 | 6016 => _ = reader.take(1)?,
            4001 | 4006 => _ = reader.take(12)?,
            4003 => _ = reader.text()?,
            1006 | 1014 | 2001..=2007 | 3000..=3010 | 4002 | 4007 | 6008..=6014 => _ = reader.take(4)?,
            _ => return None,
        }
    }
    let sane = tree.size > 0.0 && (2..=8).contains(&tree.levels.len()) && !tree.leaves.is_empty() && tree.leaves.len() <= 64
        && tree.levels.iter().all(|level| level.segments <= 64);
    if !sane {
        return None;
    }
    let quads = corners(bytes, tree.leaves.len())?;
    for (leaf, quad) in tree.leaves.iter_mut().zip(quads) {
        leaf.corners = quad;
    }
    Some(tree)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const RAMP: &str = "BezierSpline 0\t1\t0\n{\n\n\t2\n\t0 0 0.707107 0.707107 0.1\n\t1 1 0.707107 0.707107 0.1\n\n}\n";

    fn flat(value: f32) -> String {
        RAMP.replacen("0\t1\t0", &format!("{value}\t{value}\t0"), 1)
    }

    /// Un arbrisseau : un tronc droit de dix unités, dix branches, un rameau à chaque bout.
    pub(crate) fn sapling() -> Vec<u8> {
        let mut b = Vec::new();
        let int = |b: &mut Vec<u8>, v: u32| b.extend(v.to_le_bytes());
        let float = |b: &mut Vec<u8>, t: u32, v: f32| {
            b.extend(t.to_le_bytes());
            b.extend(v.to_le_bytes());
        };
        let text = |b: &mut Vec<u8>, t: u32, v: &str| {
            b.extend(t.to_le_bytes());
            b.extend((v.len() as u32).to_le_bytes());
            b.extend(v.as_bytes());
        };
        text(&mut b, 1000, "__IdvSpt_02_");
        int(&mut b, 1002);
        text(&mut b, 2000, r"C:\Atelier\\Ecorce01.tga");
        int(&mut b, 2005);
        int(&mut b, 7);
        float(&mut b, 2006, 100.0);
        // Longueur, rayon, angle, fréquence de chaque niveau.
        for (length, radius, angle, frequency) in [(0.1, 0.01, -90.0, 100.0), (0.1, 0.005, 60.0, 10.0), (0.0, 0.0, 90.0, 0.0)] {
            int(&mut b, 1016);
            for (tag, value) in [(6000, 0.0), (6001, 0.0), (6004, length), (6005, radius), (6006, 1.0), (6007, angle)] {
                // L'affinement n'emploie que son profil : plein du pied à la pointe.
                match tag {
                    6006 => text(&mut b, tag, "BezierSpline 0 1 0 { 2 0 1 1 0 0.1 1 1 1 0 0.1 }"),
                    _ => text(&mut b, tag, &flat(value)),
                }
            }
            int(&mut b, 6009);
            int(&mut b, 2);
            float(&mut b, 6010, 0.0);
            float(&mut b, 6011, 1.0);
            float(&mut b, 6012, frequency);
            int(&mut b, 1017);
        }
        float(&mut b, 3007, 0.1);
        int(&mut b, 1007);
        for (tag, [x, y]) in [(4004, [0.5f32, 0.2f32]), (4005, [0.05, 0.05])] {
            int(&mut b, tag);
            for v in [x, y, 0.0] {
                b.extend(v.to_le_bytes());
            }
        }
        int(&mut b, 1008);
        int(&mut b, 1005);
        for v in [10000, 10002, 1] {
            int(&mut b, v);
        }
        for v in [1.0f32, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
            b.extend(v.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_curve_goes_from_its_low_to_its_high_value() {
        let curve = Curve::parse(&RAMP.replacen("0\t1\t0", "10\t30\t5", 1)).unwrap();
        assert!((curve.at(0.0, 0.0) - 10.0).abs() < 1e-3);
        assert!((curve.at(0.5, 0.0) - 20.0).abs() < 0.1);
        assert!((curve.at(1.0, 0.0) - 30.0).abs() < 1e-3);
        assert!((curve.at(1.0, -1.0) - 25.0).abs() < 1e-3);
        assert!(Curve::parse("BezierSpline 0 1 0 { 2 0 0 nan 1 1 }").is_none());
    }

    #[test]
    fn the_recipe_gives_branches_and_leaves() {
        let tree = parse(&sapling()).unwrap();
        assert_eq!((tree.size, tree.seed, tree.levels.len(), tree.leaves.len()), (100.0, 7, 3, 1));
        assert_eq!(tree.levels[0].frequency, 100.0);
        assert_eq!(tree.leaves[0].origin, [0.5, 0.2]);
        assert_eq!(tree.leaves[0].corners[2], [0.0, 0.0]);
    }

    #[test]
    fn a_cut_file_is_refused_without_panicking() {
        let whole = sapling();
        for len in 0..whole.len() {
            assert!(parse(&whole[..len]).is_none(), "{len}");
        }
    }

    #[test]
    #[ignore = "nécessite les archives de Fallout New Vegas"]
    fn every_installed_tree_can_be_read() {
        let vfs = crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
        let files: Vec<_> = vfs.find(".spt").into_iter().filter(|path| path.ends_with(".spt")).collect();
        assert!(files.len() >= 10, "{files:?}");
        for path in files {
            let tree = parse(&vfs.read(&path).unwrap()).unwrap_or_else(|| panic!("{path}"));
            assert!(tree.levels.len() >= 3 && tree.leaves.iter().all(|leaf| leaf.size[0] > 0.0), "{path}");
        }
    }
}
