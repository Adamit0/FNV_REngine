//! Changer l'image d'une chose posée, en cours de jeu : ce que fait `SwapTexture`.
//!
//! 383 appels, qui montrent presque tous une diapositive : les fins de Hoover Dam et des quatre extensions,
//! leurs introductions, et les cartes que Doc Mitchell tend au joueur. Le script nomme une référence, la
//! forme de son modèle (`"##GS01:0"`) et l'image. Chacune de ces choses est seule de son espèce dans le
//! jeu : son lot de dessin n'a qu'une instance, et il suffit de lui donner une autre matière.

use super::*;
use crate::vfs::VirtualFileSystem;

/// Les bornes d'une forme du modèle, telle que le fichier la nomme.
fn bounds_of(model: &crate::formats::nif::NifModel, shape: &str) -> Option<[[f32; 3]; 2]> {
    let named = model.submeshes.iter().find(|sub| sub.name.trim().eq_ignore_ascii_case(shape.trim()));
    // Un modèle d'une seule pièce n'a pas à la nommer juste : trois scripts disent « ##Screen:0 » d'un
    // écran qui s'appelle autrement.
    let sub = named.or_else(|| Some(&model.submeshes[..]).filter(|all| all.len() == 1)?.first())?;
    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
    for point in &sub.positions {
        for a in 0..3 {
            min[a] = min[a].min(point[a]);
            max[a] = max[a].max(point[a]);
        }
    }
    (!sub.positions.is_empty()).then_some([min, max])
}

/// Le chemin tel que l'archive le connaît : les scripts taisent le dossier et l'extension.
pub(super) fn full_path(path: &str) -> String {
    let path = path.trim().replace('/', "\\").to_lowercase();
    let path = path.strip_prefix("textures\\").unwrap_or(&path);
    format!("textures\\{}.dds", path.strip_suffix(".dds").unwrap_or(path))
}

impl Renderer {
    /// Pose l'image `path` sur la forme `shape` du modèle `mesh`, posé en `position`. Rend combien de lots
    /// ont changé d'image.
    pub fn repaint(
        &mut self, vfs: &VirtualFileSystem, mesh: &str, shape: &str, path: &str, position: [f32; 3], location: u16,
    ) -> usize {
        let Some(bounds) = debris::model(vfs, mesh).and_then(|model| bounds_of(&model, shape)) else { return 0 };
        let path = full_path(path);
        let texture = match self.textures.get_whole(&path) {
            Some(known) => known,
            None => {
                let read = vfs.read_texture(&path).ok().and_then(|bytes| texture::prepare(bytes, self.textures.supports_bc()));
                let Some(prepared) = read else {
                    eprintln!("[World] Image illisible : {path}");
                    return 0;
                };
                self.textures.insert_whole(&self.device, &self.queue, &path, prepared)
            }
        };
        let near = |a: [f32; 3], b: [f32; 3], gap: f32| (0..3).all(|k| (a[k] - b[k]).abs() <= gap);
        let slack = (0..3).map(|k| bounds[1][k] - bounds[0][k]).fold(1.0f32, f32::max) * 0.02;
        let mut painted = 0;
        for group in &mut self.groups {
            let same = group.location == location && group.particles.is_none() && group.cast.is_none()
                && near(group.bounds[0], bounds[0], slack) && near(group.bounds[1], bounds[1], slack);
            let there = |(i, instance): (usize, &InstanceRaw)| {
                let at = group.base_models.get(i).unwrap_or(&instance.model_matrix)[3];
                near([at[0], at[1], at[2]], position, 0.5)
            };
            if same && group.instances.iter().enumerate().any(there) {
                group.texture = texture.clone();
                painted += 1;
            }
        }
        painted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_path_becomes_an_archive_path() {
        assert_eq!(full_path(r"interface\endgame\endscrn_PF05"), r"textures\interface\endgame\endscrn_pf05.dds");
        assert_eq!(full_path(r"textures\Clutter\a.dds"), r"textures\clutter\a.dds");
    }
}
