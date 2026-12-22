//! Silhouettes des arbres SpeedTree. Le plugin donne la taille du panneau et
//! l'archive son image. On ne décode pas ici le tronc et les branches du SPT.

use crate::formats::nif::{NifMaterial, NifModel, NifSubMesh};
use crate::vfs::VirtualFileSystem;

/// `ICON` désigne le feuillage, pas la silhouette. Celle-ci porte le nom
/// du modèle et se trouve dans un autre dossier de l'archive.
fn image(path: &str) -> Option<String> {
    let (name, ext) = path.rsplit(['\\', '/']).next()?.rsplit_once('.')?;
    if name.is_empty() || name.contains(['|', ':']) || !ext.eq_ignore_ascii_case("spt") {
        return None;
    }
    Some(format!(r"textures\trees\billboards\{name}.dds"))
}

pub(super) fn read(vfs: &VirtualFileSystem, path: &str, size: [f32; 2]) -> Result<NifModel, String> {
    let diffuse = image(path).ok_or_else(|| format!("Nom d'arbre invalide : {path}"))?;
    if !vfs.exists(&diffuse) {
        return Err(format!("Silhouette d'arbre introuvable : {diffuse}"));
    }
    let mut model = NifModel {
        submeshes: vec![panels(diffuse, size)],
        ..Default::default()
    };
    super::texture::key_materials(&mut model);
    Ok(model)
}

/// Deux panneaux fixes en croix évitent de voir l'arbre de profil et de
/// faire tourner son ombre avec la caméra. Ils partagent le pied, le vent,
/// la découpe alpha et un seul lot instancié. Aucune collision inventée.
fn panels(diffuse: String, [width, height]: [f32; 2]) -> NifSubMesh {
    let r = width * 0.5;
    let mut mesh = NifSubMesh {
        material: NifMaterial {
            diffuse: Some(diffuse),
            alpha_threshold: Some(0.5),
            two_sided: true,
            ..Default::default()
        },
        ..Default::default()
    };
    for [x, y] in [[r, 0.], [0., r]] {
        let i = mesh.positions.len() as u32;
        mesh.positions.extend([[-x, -y, 0.], [x, y, 0.], [x, y, height], [-x, -y, height]]);
        mesh.uvs.extend([[0., 1.], [1., 1.], [1., 0.], [0., 0.]]);
        // La lumière vient du ciel pour l'ensemble du feuillage. Un panneau
        // sombre croisant un panneau clair laisserait voir la construction.
        mesh.normals.extend([[0., 0., 1.]; 4]);
        mesh.indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billboard_names_come_from_the_model() {
        for path in [r"\Saule.spt", "arbres/Saule.SPT", "Saule.SpT"] {
            assert_eq!(image(path).as_deref(), Some(r"textures\trees\billboards\Saule.dds"));
        }
        for path in ["Saule.nif", ".spt", r"\", "a|b.spt"] {
            assert_eq!(image(path), None);
        }
    }

    #[test]
    fn both_panels_start_at_the_root_with_the_foot_of_the_image() {
        let mesh = panels("arbre.dds".into(), [120., 320.]);
        assert_eq!(mesh.triangle_count(), 4);
        assert!(mesh.material.two_sided);
        assert_eq!(mesh.material.alpha_threshold, Some(0.5));
        assert!(mesh.indices.iter().all(|&i| (i as usize) < mesh.positions.len()));
        assert_eq!(mesh.positions.len(), mesh.uvs.len());
        for (&[x, y, z], &[_, v]) in mesh.positions.iter().zip(&mesh.uvs) {
            assert_eq!(x.abs() + y.abs(), 60.);
            assert_eq!(z, (1. - v) * 320.);
        }
        assert_eq!(mesh.positions[0], [-60., 0., 0.]);
        assert_eq!(mesh.positions[4], [0., -60., 0.]);
    }

    #[test]
    #[ignore = "nécessite les archives et le plugin de Fallout New Vegas"]
    fn installed_speedtrees_have_a_drawable_silhouette() {
        let data = crate::vfs::installed_data();
        let vfs = VirtualFileSystem::mount(&data).unwrap();
        let esm = crate::formats::esm::load(&data.join(crate::DEFAULT_ESM)).unwrap();
        assert!(!esm.tree_sizes.is_empty());
        for (path, &size) in &esm.tree_sizes {
            let model = read(&vfs, path, size).unwrap();
            assert!(model.collision.is_empty());
            let key = model.submeshes[0].material.diffuse.as_deref().unwrap();
            let bytes = vfs.read_texture(key.split('|').next().unwrap()).unwrap();
            assert!(crate::formats::dds::parse(bytes).is_some());
        }
    }
}
