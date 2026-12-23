//! Les voiles : poussière, brume, fumée et faisceaux posés dans le décor sous forme de nappes.
//!
//! Une nappe est une feuille, et tout ce qui le rappelle la trahit : sa tranche, ses plis, la ligne
//! où elle entre dans un rocher. À la carrière, vingt feuilles de poussière se croisaient ainsi en
//! arêtes nettes. Le jeu prévoit de quoi cacher les deux premiers : chaque `BSShaderNoLightingProperty`
//! porte deux angles et deux opacités, et la surface s'efface en passant de l'un à l'autre, donc
//! partout où on la voit par la tranche. Le bit 6 de `BSShaderFlags` l'allume : 1 387 des 4 616
//! surfaces d'effets l'ont, et ce sont toutes des fumées, des flammes et des faisceaux.
//!
//! Le reste est ajouté par le moteur : la nappe s'efface en approchant du décor et de l'œil, et la
//! poussière reçoit la lumière du dehors. Elle n'avait que la couleur de sa texture, et brillait la nuit.
use super::shaders::{MATERIAL_ADDITIVE, MATERIAL_GLOW, MATERIAL_PARTICLE, MATERIAL_UNLIT};
use super::skin::SKIN;
use crate::formats::nif::{BlendMode, NifMaterial};

/// Bit 6 de `BSShaderFlags` : l'opacité suit l'angle de vue.
const FALLOFF: u32 = 1 << 6;

/// Les seize bits hauts des drapeaux d'instance, que les matières laissent libres sur un effet : cinq
/// bits par angle, trois par opacité. Le jeu n'emploie que sept opacités, de 0 à 1.
const SHIFT: u32 = 16;

/// Ce qu'un matériau ajoute à ses drapeaux. Zéro : ce n'est pas un voile.
pub(super) fn pack(material: &NifMaterial) -> u32 {
    let Some(falloff) = material.falloff else { return 0 };
    if !material.unlit || material.blend == BlendMode::Opaque || material.shader_flags & FALLOFF == 0 {
        return 0;
    }
    let step = |value: f32, steps: f32| (value.clamp(0.0, 1.0) * steps).round() as u32;
    let (start, stop) = (step(falloff.start, 31.0), step(falloff.stop, 31.0));
    if start == stop {
        return 0;
    }
    (start | stop << 5 | step(falloff.start_opacity, 7.0) << 10 | step(falloff.stop_opacity, 7.0) << 13) << SHIFT
}

/// Une nappe de matière, que la lumière éclaire, et non une lueur.
///
/// Rien dans le fichier ne les sépare : la poussière de la carrière et les projecteurs du Lucky 38 ont
/// les mêmes drapeaux. Le nom de la texture, si. Les variantes « night » sont déjà peintes sombres.
pub(super) fn is_dust(material: &NifMaterial) -> bool {
    let Some(name) = material.diffuse.as_ref().map(|path| path.to_ascii_lowercase()) else { return false };
    let name = name.rsplit(['\\', '/']).next().unwrap_or_default();
    material.blend == BlendMode::Alpha
        && material.emissive <= 1.01
        && ["dust", "smoke", "cloud"].iter().any(|word| name.contains(word))
        && !name.contains("night")
}

/// Ces drapeaux d'instance sont-ils ceux d'un voile ?
pub(super) fn is_veil(flags: u32) -> bool {
    flags >> SHIFT != 0 && flags & SKIN == 0 && flags & (MATERIAL_UNLIT | MATERIAL_PARTICLE) != 0
}

/// Sur quelle distance un voile de ce rayon s'efface contre le décor, rangée à la place de la lumière
/// émise. En proportion : un éclair de tir ne doit pas disparaître dans le canon.
pub(super) fn softness(flags: u32, radius: f32) -> Option<f32> {
    if !is_veil(flags) || flags & MATERIAL_GLOW != 0 {
        return None;
    }
    Some(match flags & MATERIAL_ADDITIVE != 0 {
        // Un faisceau part d'une lampe ou d'une vitre, et doit la toucher.
        true => (radius * 0.05).clamp(2.0, 64.0),
        false => (radius * 0.12).clamp(8.0, 256.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::nif::Falloff;
    use crate::render::world::material_flags;

    fn dust() -> NifMaterial {
        NifMaterial {
            diffuse: Some(r"textures\effects\nv\fx_Limestoneduststorm.dds".into()),
            blend: BlendMode::Alpha,
            unlit: true,
            shader_flags: 0x8208_0148,
            falloff: Some(Falloff { start: 0.7071, stop: 0.1736, start_opacity: 1.0, stop_opacity: 0.0 }),
            ..Default::default()
        }
    }

    #[test]
    fn dust_is_a_lit_veil_and_a_beam_is_not() {
        let flags = material_flags(&dust());
        assert!(is_veil(flags));
        assert_eq!(flags & (MATERIAL_UNLIT | MATERIAL_PARTICLE), MATERIAL_PARTICLE);
        assert_eq!((flags >> 16 & 31, flags >> 21 & 31, flags >> 26 & 7, flags >> 29), (22, 5, 7, 0));

        let beam = NifMaterial { diffuse: Some(r"textures\effects\nv\LightFogScroll.dds".into()), ..dust() };
        let flags = material_flags(&beam);
        assert!(is_veil(flags));
        assert_eq!(flags & (MATERIAL_UNLIT | MATERIAL_PARTICLE), MATERIAL_UNLIT);
    }

    #[test]
    fn without_the_bit_or_the_blend_nothing_changes() {
        for material in [
            NifMaterial { shader_flags: 0x8208_0108, ..dust() },
            NifMaterial { blend: BlendMode::Opaque, ..dust() },
            NifMaterial { falloff: None, ..dust() },
        ] {
            let flags = material_flags(&material);
            assert!(!is_veil(flags));
            assert_eq!(flags & (MATERIAL_UNLIT | MATERIAL_PARTICLE), MATERIAL_UNLIT);
            assert_eq!(softness(flags, 1000.0), None);
        }
    }

    #[test]
    fn a_small_flash_keeps_touching_its_barrel() {
        let flash = material_flags(&NifMaterial { blend: BlendMode::Additive, ..dust() });
        assert_eq!(softness(flash, 10.0), Some(2.0));
        assert_eq!(softness(material_flags(&dust()), 1000.0), Some(120.0));
    }

    /// Les nappes de la carrière et de Hidden Valley, telles que le jeu les livre.
    #[test]
    #[ignore = "lit l'installation du jeu"]
    fn installed_dust_fades_on_edge() {
        let vfs = crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
        for path in [r"meshes\effects\nv\nvlimestoneduststormhalfviz.nif", r"meshes\effects\nv\nvsandstorm.nif"] {
            let model = crate::formats::nif::parse(&vfs.read(path).unwrap()).unwrap();
            assert!(!model.submeshes.is_empty());
            for part in model.submeshes.iter().filter(|part| part.material.diffuse.is_some()) {
                assert!(is_veil(material_flags(&part.material)) && is_dust(&part.material), "{path}");
                assert_eq!(part.normals.len(), part.positions.len());
            }
        }
    }
}
