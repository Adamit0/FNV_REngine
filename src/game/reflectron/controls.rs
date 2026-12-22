//! Les curseurs du visage : `facegen\si.ctl`, le fichier de réglages de FaceGen.
//!
//! Un visage est fait de coefficients — cinquante pour la forme, cinquante pour la teinte — dont
//! aucun ne veut dire quelque chose à lui seul. Ce fichier donne des directions qui, elles, ont un
//! nom : « Nose - bridge short / long » est un vecteur unité dans l'espace des cinquante, et la
//! position du curseur est la projection du visage dessus. Il y en a 56 pour la forme et 33 pour la
//! teinte ; 26 autres, pour l'asymétrie, que le jeu ne montre pas.
//!
//! Le plugin les nomme par leur rang : `sRSMShapeOption43` est le 43ᵉ curseur, « Longueur du
//! pont ». Le jeu n'en montre que ceux qui ont un nom, 50 sur 56. Pour la teinte, les réglages
//! `sRSMToneOption` sautent des rangs ; la table [`TONES`] les rapproche par leur sens.

use crate::formats::esm::EsmContents;

/// Jusqu'où va un curseur, de part et d'autre du visage moyen. Sur les 3 816 personnages du plugin,
/// 99 % des projections tiennent sous 6,3 pour la forme et 5,6 pour la teinte ; les visages
/// prédéfinis montent à 13,5, qu'on borne à l'affichage sans les ramener.
pub const REACH: f32 = 10.0;

pub struct Control {
    pub name: String,
    axis: Vec<f32>,
}

impl Control {
    /// Où en est le curseur pour ces coefficients.
    pub fn value(&self, face: &[f32]) -> f32 {
        self.axis.iter().zip(face).map(|(a, c)| a * c).sum()
    }

    /// Mène le curseur à `value`, sans toucher à ce qui lui est orthogonal.
    pub fn set(&self, face: &mut Vec<f32>, value: f32) {
        if face.len() < self.axis.len() {
            face.resize(self.axis.len(), 0.0);
        }
        let norm: f32 = self.axis.iter().map(|a| a * a).sum::<f32>().max(1e-6);
        let step = (value - self.value(face)) / norm;
        for (c, a) in face.iter_mut().zip(&self.axis) {
            *c += a * step;
        }
    }
}

#[derive(Default)]
pub struct Controls {
    pub shape: Vec<Control>,
    pub tone: Vec<Control>,
}

impl Controls {
    /// Lit le fichier : signature, deux versions, les quatre tailles, puis quatre listes de
    /// curseurs — forme, asymétrie, teinte, asymétrie de teinte. La suite (les moyennes par ethnie,
    /// par âge) n'est pas lue.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let mut rest = bytes.strip_prefix(b"FRCTL001")?;
        let mut take = |count: usize| -> Option<&[u8]> {
            let (head, tail) = rest.split_at_checked(count)?;
            rest = tail;
            Some(head)
        };
        take(8)?;
        let mut sizes = [0usize; 4];
        for size in &mut sizes {
            *size = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        }
        let mut lists: [Vec<Control>; 4] = Default::default();
        for (list, size) in lists.iter_mut().zip(sizes) {
            let count = u32::from_le_bytes(take(4)?.try_into().ok()?);
            for _ in 0..count {
                let axis = take(size.checked_mul(4)?)?.as_chunks::<4>().0.iter().map(|&b| f32::from_le_bytes(b)).collect();
                let length = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
                let name = String::from_utf8_lossy(take(length)?).trim_end_matches('\0').to_string();
                list.push(Control { name, axis });
            }
        }
        let [shape, _, tone, _] = lists;
        Some(Self { shape, tone })
    }
}

/// Les parties du visage : le réglage qui les nomme, le nom à défaut, et par quoi commencent leurs
/// curseurs dans le fichier.
pub const PARTS: [(&str, &str, &[&str]); 9] = [
    ("sRSMGeneral", "Général", &["Face", "Temples"]),
    ("sForehead", "Front", &["Forehead"]),
    ("sBrow", "Sourcils", &["Brow"]),
    ("sEyes", "Yeux", &["Eyes"]),
    ("sNose", "Nez", &["Nose"]),
    ("sCheeks", "Joues", &["Cheek"]),
    ("sMouth", "Bouche", &["Mouth"]),
    ("sJaw", "Mâchoire", &["Jaw"]),
    ("sChin", "Menton", &["Chin"]),
];

/// Les teintes par partie du visage : pour chacune, le numéro du réglage qui la nomme et le rang
/// du curseur.
pub const TONES: [(&str, &str, &[(u8, u8)]); 8] = [
    ("sComplexion", "Peau", &[(24, 29), (25, 30), (26, 31)]),
    ("sRSMEyeSockets", "Orbites", &[(8, 7), (9, 8)]),
    ("sEyebrows", "Sourcils", &[(10, 11), (11, 12), (12, 13), (13, 14), (14, 15)]),
    ("sRSMEyelids", "Paupières", &[(15, 17), (16, 18), (17, 19)]),
    ("sEyes", "Yeux", &[(18, 20), (19, 21)]),
    ("sLips", "Lèvres", &[(20, 23), (21, 24)]),
    ("sRSMMisc", "Divers", &[(7, 6), (22, 25), (23, 26)]),
    ("sBeard", "Barbe", &[(1, 0), (2, 1), (3, 2), (4, 3), (5, 4)]),
];

/// Les curseurs de forme d'une partie : leur rang et leur nom.
pub fn shapes(esm: &EsmContents, controls: &Controls, part: usize) -> Vec<(usize, String)> {
    let Some((_, _, starts)) = PARTS.get(part) else { return Vec::new() };
    let of = |name: &str| starts.iter().any(|start| name.starts_with(start));
    let ranks = controls.shape.iter().enumerate().filter(|(_, c)| of(&c.name));
    ranks.map(|(rank, _)| (rank, label(esm, "Shape", rank + 1))).filter(|(_, name)| !name.is_empty()).collect()
}

/// Les curseurs de teinte d'une partie.
pub fn tones(esm: &EsmContents, controls: &Controls, part: usize) -> Vec<(usize, String)> {
    let Some((_, _, list)) = TONES.get(part) else { return Vec::new() };
    list.iter()
        .map(|&(number, rank)| (usize::from(rank), label(esm, "Tone", usize::from(number))))
        .filter(|(rank, name)| *rank < controls.tone.len() && !name.is_empty())
        .collect()
}

fn label(esm: &EsmContents, kind: &str, number: usize) -> String {
    esm.text(&format!("sRSM{kind}Option{number:02}"), "").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slider_moves_its_own_direction_only() {
        let nose = Control { name: "Nose".into(), axis: vec![0.6, 0.8, 0.0] };
        let across = Control { name: "Across".into(), axis: vec![-0.8, 0.6, 0.0] };
        let mut face = vec![1.0, 2.0, 3.0];
        let before = across.value(&face);
        nose.set(&mut face, -4.0);
        assert!((nose.value(&face) + 4.0).abs() < 1e-5);
        assert!((across.value(&face) - before).abs() < 1e-5);
        assert_eq!(face[2], 3.0);
        let mut empty = Vec::new();
        nose.set(&mut empty, 1.0);
        assert!((nose.value(&empty) - 1.0).abs() < 1e-5, "un visage sans coefficients part du visage moyen");
    }

    #[test]
    fn a_truncated_file_is_refused() {
        assert!(Controls::read(b"FRCTL001\0\0\0\0").is_none());
        assert!(Controls::read(b"autre chose").is_none());
    }

    #[test]
    #[ignore = "lit les archives du jeu"]
    fn installed_sliders_are_named_and_the_preset_faces_are_there() {
        let data = crate::vfs::installed_data();
        let vfs = crate::vfs::VirtualFileSystem::mount(data.clone()).unwrap();
        let esm = crate::formats::esm::load(&data.join("FalloutNV.esm")).unwrap();
        let controls = Controls::read(&vfs.read(r"facegen\si.ctl").unwrap()).unwrap();
        assert_eq!((controls.shape.len(), controls.tone.len()), (56, 33));
        let named: usize = (0..PARTS.len()).map(|part| shapes(&esm, &controls, part).len()).sum();
        let toned: usize = (0..TONES.len()).map(|part| tones(&esm, &controls, part).len()).sum();
        println!("{named} curseurs de forme, {toned} de teinte");
        for part in 0..PARTS.len() {
            println!("{} : {:?}", PARTS[part].1, shapes(&esm, &controls, part));
        }
        assert!((named, toned) == (43, 25));
        let presets = esm.actors.values().filter(|a| a.preset && a.face.is_some()).count();
        assert_eq!(presets, 80, "dix par ethnie et par sexe");
    }
}
