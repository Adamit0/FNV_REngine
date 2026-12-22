//! Silhouettes des arbres SpeedTree. Le plugin donne la taille du panneau et
//! l'archive son image. On ne décode pas ici le tronc et les branches du SPT.

use crate::formats::esm::Billboard;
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

pub(super) fn read(vfs: &VirtualFileSystem, path: &str, panel: Billboard) -> Result<NifModel, String> {
    let diffuse = image(path).ok_or_else(|| format!("Nom d'arbre invalide : {path}"))?;
    if !vfs.exists(&diffuse) {
        return Err(format!("Silhouette d'arbre introuvable : {diffuse}"));
    }
    let mut model = NifModel {
        submeshes: vec![panels(diffuse, panel)],
        ..Default::default()
    };
    super::texture::key_materials(&mut model);
    Ok(model)
}

/// Deux panneaux fixes en croix évitent de voir l'arbre de profil et de
/// faire tourner son ombre avec la caméra. Ils partagent le pied, le vent,
/// la découpe alpha et un seul lot instancié. Aucune collision inventée.
fn panels(diffuse: String, panel: Billboard) -> NifSubMesh {
    let [width, height] = panel.size;
    // Les branches et le feuillage se partagent une seule image. Approcher
    // leurs atténuations par un dégradé du pied à la cime, identique sur les
    // deux panneaux. Le shader lit l'atténuation, et l'alpha reste libre pour le vent.
    let [foot, top] = panel.dimming.map(|dim| {
        let amount = (dim * 255.).round() as u8;
        [amount, amount, amount, 255]
    });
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
        mesh.colors.extend([foot, foot, top, top]);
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
        let mesh = panels("arbre.dds".into(), Billboard { size: [120., 320.], dimming: [0.2, 0.6] });
        assert_eq!(mesh.colors.len(), 8);
        assert_eq!(mesh.colors[..4], mesh.colors[4..]);
        assert_eq!(mesh.colors[0], [51, 51, 51, 255]);
        assert_eq!(mesh.colors[2], [153, 153, 153, 255]);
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
        assert!(!esm.billboards.is_empty());
        for (path, &panel) in &esm.billboards {
            let model = read(&vfs, path, panel).unwrap();
            assert!(model.collision.is_empty());
            let key = model.submeshes[0].material.diffuse.as_deref().unwrap();
            let bytes = vfs.read_texture(key.split('|').next().unwrap()).unwrap();
            assert!(crate::formats::dds::parse(bytes).is_some());
        }
    }
}
