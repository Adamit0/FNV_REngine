//! Les caméras animées du V.A.T.S. (`meshes\vatscameras\`).
//!
//! Le fichier ne contient aucune forme : un nœud racine que déplace un `NiTransformController`, et
//! une `NiCamera` dont un `BSFrustumFOVController` ouvre ou ferme le champ. La position se lit dans
//! le repère de l'action : +Y du tireur vers sa cible, +X à droite, l'origine au milieu du corps.
//! La rotation est petite partout (0,77 radian au plus sur `DocuGunCamRight01`, qui passe pourtant
//! de devant le tireur à derrière lui) : elle s'ajoute au regard vers la cible, elle ne le remplace
//! pas.

use super::{Cursor, FloatTrack, NifError, NifTransform, index_blocks, parse_header, sample_keys};

/// Demi-champ horizontal en 4/3 quand le fichier n'en donne pas : celui de toutes les `NiCamera` du
/// dossier sans contrôleur, `simplefronthitl03.nif` compris.
const HALF_WIDTH: f32 = 0.767;

#[derive(Debug, Clone, Default)]
pub struct Path {
    positions: Vec<(f32, [f32; 3])>,
    turns: Vec<(f32, [f32; 4])>,
    widths: FloatTrack,
}

/// Où est la caméra à un instant de son parcours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub position: [f32; 3],
    /// Ce qui s'ajoute au regard : colonnes droite, avant, haut.
    pub turn: [[f32; 3]; 3],
    /// Tangente du demi-champ vertical.
    pub half_height: f32,
}

impl Path {
    pub fn read(bytes: &[u8]) -> Result<Self, NifError> {
        let mut c = Cursor::new(bytes);
        let header = parse_header(&mut c)?;
        let idx = index_blocks(&mut c, &header);
        // Une seule piste de chaque sorte par fichier : la plus basse, si un export en gardait deux.
        let first = |i: &&usize| **i;
        let keys = idx.transform_data.keys().min_by_key(first).and_then(|i| idx.transform_data.get(i));
        let widths = idx.float_data.keys().min_by_key(first).and_then(|i| idx.float_data.get(i));
        // `stationary.nif` et ses semblables n'ont pas de piste : le nœud racine porte la pose.
        let still = idx.transforms.keys().min_by_key(first).and_then(|i| idx.transforms.get(i));
        let mut path = Path { widths: widths.cloned().unwrap_or_default(), ..Default::default() };
        if let Some(keys) = keys {
            path.positions = keys.translation.clone();
            path.turns = keys.rotation.clone();
        }
        if path.positions.is_empty() {
            path.positions = still.map(|t| (0., t.translation)).into_iter().collect();
        }
        Ok(path)
    }

    pub fn at(&self, time: f32) -> View {
        let turn = NifTransform::from_quaternion(self.turn(time), [0.; 3], 1.).rotation;
        // Tenir la dernière clé : `FloatTrack::sample` recommencerait au début.
        let last = self.widths.duration();
        let width = match self.widths.is_empty() {
            true => HALF_WIDTH,
            false => self.widths.sample(time.clamp(0., (last - 1e-3).max(0.))),
        };
        View { position: sample_keys(&self.positions, time), turn, half_height: (width * 0.75).clamp(0.05, 1.5) }
    }

    fn turn(&self, time: f32) -> [f32; 4] {
        let after = self.turns.partition_point(|&(t, _)| t <= time);
        let Some(&(t0, a)) = self.turns.get(after.saturating_sub(1)) else { return [1., 0., 0., 0.] };
        let Some(&(t1, b)) = self.turns.get(after) else { return a };
        let k = if t1 > t0 { ((time - t0) / (t1 - t0)).clamp(0., 1.) } else { 0. };
        // Deux quaternions opposés disent la même chose : prendre le plus court chemin.
        let near = if (0..4).map(|i| a[i] * b[i]).sum::<f32>() < 0. { -1. } else { 1. };
        std::array::from_fn(|i| a[i] * (1. - k) + b[i] * near * k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_holds_its_last_key() {
        let path = Path {
            positions: vec![(0., [0.; 3]), (2., [10., 0., 0.])],
            turns: vec![(0., [1., 0., 0., 0.]), (2., [-1., 0., 0., 0.])],
            widths: FloatTrack::from_keys(vec![(0., 0.4), (1., 0.8)]),
        };
        assert_eq!(path.at(1.).position, [5., 0., 0.]);
        assert_eq!(path.at(9.).position, [10., 0., 0.]);
        assert!((path.at(9.).half_height - 0.6).abs() < 0.01);
        assert_eq!(path.at(1.).turn, [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
        assert!((Path::default().at(3.).half_height - 0.575).abs() < 1e-3);
    }

    #[test]
    #[ignore = "nécessite les archives du jeu"]
    fn installed_cameras_all_read_and_stay_near_the_fighters() {
        let vfs = crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
        let files = vfs.find(r"meshes\vatscameras\");
        assert!(files.len() > 60, "{}", files.len());
        for file in files.iter().filter(|f| f.ends_with(".nif") && !f.contains("nukedeath")) {
            let path = Path::read(&vfs.read_mesh(file).unwrap()).unwrap();
            for time in [0., 1., 5., 40.] {
                let view = path.at(time);
                let far = view.position.iter().map(|v| v * v).sum::<f32>().sqrt();
                assert!(far.is_finite() && far < 3000., "{file} : {view:?}");
            }
        }
        let back = Path::read(&vfs.read_mesh(r"meshes\vatscameras\docubackcamright01.nif").unwrap()).unwrap().at(0.);
        assert!((back.position[1] + 93.3).abs() < 0.1 && (back.half_height - 0.525).abs() < 0.002, "{back:?}");
    }
}
