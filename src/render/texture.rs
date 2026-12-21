//! Gestion des textures GPU : décodage, mise en cache et upload.
//!
//! Trois corrections importantes par rapport à la version précédente, qui appelait
//! `image::load_from_memory(...).to_rgba8()` puis uploadait un unique niveau non compressé :
//!
//! 1. **Les blocs compressés partent tels quels vers le GPU.** Une diffuse 1024x1024 en DXT1
//!    occupe 512 Ko de VRAM au lieu de 4 Mo, et on économise la décompression CPU de chaque
//!    texture au chargement.
//! 2. **On conserve les mips à partir de la qualité choisie.** Sans eux, le sol et les objets
//!    lointains scintillaient à chaque mouvement de caméra, et chaque pixel affiché tapait dans
//!    une texture pleine résolution — le pire cas pour le cache de texture du GPU.
//! 3. **Les textures sont dédupliquées par chemin.** Des centaines de modèles partagent les
//!    mêmes textures de béton, de sable ou de métal ; elles n'étaient chargées, décodées et
//!    uploadées qu'une fois par modèle.

use std::collections::HashMap;
use std::sync::Arc;

use crate::formats::dds::{self, DdsFormat};

mod cache;
mod filter;
mod upscale;

// Une image de menu peut aussi servir au décor, avec une autre résolution.
pub(super) const UI_PREFIX: &str = "ui:";

/// Une texture décodée côté CPU, prête à être uploadée. Volontairement `Send` : la préparation
/// (lecture VFS + décodage) tourne sur les threads rayon, l'upload sur le thread GPU.
pub enum PreparedTexture {
    /// Cas courant : données par blocs, transmises sans transformation.
    Dds(dds::DdsImage),
    /// Repli pour les formats que `dds` ne gère pas (DX10) ou les fichiers non-DDS.
    Rgba8 { width: u32, height: u32, pixels: Vec<u8> },
}

impl PreparedTexture {
    /// La texture porte-t-elle une transparence exploitable ? Voir `DdsImage::has_alpha`.
    ///
    /// Le repli RGBA8 en a toujours un : soit le fichier en avait un, soit `image` l'a rempli
    /// d'opaque, et dans les deux cas l'alpha échantillonné veut dire ce qu'il dit.
    pub fn has_alpha(&self) -> bool {
        match self {
            PreparedTexture::Dds(img) => img.has_alpha,
            PreparedTexture::Rgba8 { .. } => true,
        }
    }
}

/// Décode des octets de texture. Purement CPU, sans accès GPU : appelable en parallèle.
///
/// `supports_bc` indique si le GPU sait échantillonner les formats par blocs. Dans le cas
/// contraire (très rare sur desktop), on repasse par `image` pour obtenir du RGBA8.
pub fn prepare(mut bytes: Vec<u8>, supports_bc: bool) -> Option<PreparedTexture> {
    if supports_bc && let Some(img) = dds::parse_or_keep(&mut bytes) {
        return Some(PreparedTexture::Dds(img));
    }

    // Repli : `image` sait décoder les DDS DXT1/3/5 vers du RGBA8, ainsi que PNG/TGA/BMP pour
    // les textures de remplacement posées en fichiers libres par les mods.
    let decoded = image::load_from_memory(&bytes).ok()?.into_rgba8();
    let (width, height) = decoded.dimensions();
    Some(PreparedTexture::Rgba8 { width, height, pixels: decoded.into_raw() })
}

/// Traduit un format DDS en format wgpu. Les diffuses sont interprétées en sRGB (elles ont été
/// peintes dans cet espace), les canaux techniques (BC4/BC5, normal maps) restent linéaires.
fn wgpu_format(format: DdsFormat, srgb: bool) -> wgpu::TextureFormat {
    use wgpu::TextureFormat as F;
    match (format, srgb) {
        (DdsFormat::Bc1, true) => F::Bc1RgbaUnormSrgb,
        (DdsFormat::Bc1, false) => F::Bc1RgbaUnorm,
        (DdsFormat::Bc2, true) => F::Bc2RgbaUnormSrgb,
        (DdsFormat::Bc2, false) => F::Bc2RgbaUnorm,
        (DdsFormat::Bc3, true) => F::Bc3RgbaUnormSrgb,
        (DdsFormat::Bc3, false) => F::Bc3RgbaUnorm,
        (DdsFormat::Bc4, _) => F::Bc4RUnorm,
        (DdsFormat::Bc5, _) => F::Bc5RgUnorm,
        (DdsFormat::Rgba8, true) => F::Rgba8UnormSrgb,
        (DdsFormat::Rgba8, false) => F::Rgba8Unorm,
    }
}

pub struct TextureManager {
    pub layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Chemin normalisé -> bind group partagé.
    cache: HashMap<String, Arc<wgpu::BindGroup>>,
    /// Texture blanche 1x1, pour tout matériau sans diffuse ou dont la texture a échoué.
    default: Arc<wgpu::BindGroup>,
    supports_bc: bool,
    uploaded_bytes: u64,
    // Appliquer le choix à la prochaine scène, une fois le cache vidé. Sinon
    // deux objets chargés dans la même pièce pourraient avoir des qualités différentes.
    mip_skip: u32,
    pub(super) next_mip_skip: u32,
    pub(super) upscale: upscale::Loader,
}

impl TextureManager {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, supports_bc: bool, max_anisotropy: u16) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Texture Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        // Filtrage trilinéaire + anisotropie : indispensable sur le sol du Mojave, vu à
        // rasance sur des dizaines de milliers d'unités.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Sampler diffus"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            anisotropy_clamp: max_anisotropy.max(1),
            ..Default::default()
        });

        let default = Arc::new(create_solid_bind_group(device, queue, &layout, &sampler, [255, 255, 255, 255]));

        Self {
            layout,
            sampler,
            cache: HashMap::new(),
            default,
            supports_bc,
            uploaded_bytes: 0,
            mip_skip: 0,
            next_mip_skip: 0,
            upscale: upscale::Loader::default(),
        }
    }

    pub fn supports_bc(&self) -> bool {
        self.supports_bc
    }

    pub fn default_bind_group(&self) -> Arc<wgpu::BindGroup> {
        self.default.clone()
    }

    pub fn cached_count(&self) -> usize {
        self.cache.len()
    }

    /// Somme des octets transmis au GPU depuis le dernier changement de scène.
    pub fn uploaded_bytes(&self) -> u64 {
        self.uploaded_bytes
    }

    /// Une texture RGBA réécrite à chaque image — celle d'une vidéo. Hors cache : son contenu
    /// change soixante fois plus souvent qu'on ne la crée.
    pub fn streamed(&self, device: &wgpu::Device, key: &str, width: u32, height: u32) -> (wgpu::Texture, Arc<wgpu::BindGroup>) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(key),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(key),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        }));
        (texture, bind_group)
    }

    /// Récupère un bind group déjà en cache.
    pub fn get(&self, key: &str) -> Option<Arc<wgpu::BindGroup>> {
        self.cache.get(key).cloned()
    }

    /// Uploade une texture préparée et la met en cache sous `key`. Si `key` est déjà connue, la
    /// version en cache est renvoyée sans rien uploader.
    pub fn insert(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
        prepared: PreparedTexture,
    ) -> Arc<wgpu::BindGroup> {
        if let Some(existing) = self.cache.get(key) {
            return existing.clone();
        }

        let Some(bind_group) = self.bind(device, queue, key, &prepared, None) else {
            return self.default.clone();
        };

        if let PreparedTexture::Dds(image) = &prepared {
            self.upscale.offer(key, image);
        }
        self.cache.insert(key.to_string(), bind_group.clone());
        bind_group
    }

    fn bind(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
        prepared: &PreparedTexture,
        extra: Option<&[u8]>,
    ) -> Option<Arc<wgpu::BindGroup>> {
        let view = self.upload_levels(device, queue, key, prepared, extra)?;
        Some(Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(key),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })))
    }

    /// Uploade une texture et rend sa vue, sans bind group ni cache.
    ///
    /// C'est la voie du ciel : ses textures ne se dessinent pas une par une comme les matériaux du
    /// décor mais toutes ensemble dans un même bind group — quatre couches de nuages, la lune —
    /// que le shader échantillonne d'un seul tenant.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
        prepared: PreparedTexture,
    ) -> Option<wgpu::TextureView> {
        self.upload_levels(device, queue, key, &prepared, None)
    }

    fn upload_levels(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
        prepared: &PreparedTexture,
        extra: Option<&[u8]>,
    ) -> Option<wgpu::TextureView> {
        // Le tri des transparences a déjà vu l'alpha du niveau d'origine.
        // La réduction ne change que la texture créée, sans recopier ses pixels.
        let (format, width, height, levels) = match prepared {
            PreparedTexture::Dds(img) => {
                let levels = mip_levels(img, key, self.mip_skip)?;
                let (w, h, _) = img.mip(levels.start as usize)?;
                (wgpu_format(img.format, true), w, h, levels)
            }
            PreparedTexture::Rgba8 { width, height, .. } => {
                (wgpu::TextureFormat::Rgba8UnormSrgb, *width, *height, 0..1)
            }
        };
        let offset = u32::from(extra.is_some());
        let (width, height) = (width.checked_mul(1 + offset)?, height.checked_mul(1 + offset)?);
        if width == 0 || height == 0 || width.max(height) > device.limits().max_texture_dimension_2d {
            return None;
        }

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(key),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: levels.len() as u32 + offset,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        if let Some(level) = extra {
            write_level(queue, &texture, 0, width, height, level, DdsFormat::Bc1);
            self.uploaded_bytes += level.len() as u64;
        }
        match prepared {
            PreparedTexture::Dds(img) => {
                for (target, source) in levels.enumerate() {
                    let (w, h, data) = img.mip(source as usize)?;
                    write_level(queue, &texture, target as u32 + offset, w, h, data, img.format);
                    self.uploaded_bytes += data.len() as u64;
                }
            }
            PreparedTexture::Rgba8 { width, height, pixels } => {
                write_level(queue, &texture, 0, *width, *height, pixels, DdsFormat::Rgba8);
                self.uploaded_bytes += pixels.len() as u64;
            }
        }

        Some(texture.create_view(&wgpu::TextureViewDescriptor::default()))
    }

    /// Vide le cache (changement de scène). Les bind groups encore référencés par des groupes
    /// de rendu restent valides grâce au comptage de références.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.uploaded_bytes = 0;
        self.mip_skip = self.next_mip_skip;
        self.upscale.clear(self.supports_bc && self.mip_skip == 0);
    }
}

/// Seul le premier niveau doit avoir des dimensions multiples du bloc pour
/// créer la texture. Les suivants restent utiles au loin, jusqu'au texel 1×1.
fn mip_levels(img: &dds::DdsImage, key: &str, skip: u32) -> Option<std::ops::Range<u32>> {
    let end = img.mip_count();
    let mut aligned = end;
    if img.format.is_block_compressed() {
        aligned = (0..end)
            .take_while(|&i| img.mip(i as usize).is_some_and(|(w, h, _)| w % 4 == 0 && h % 4 == 0))
            .count() as u32;
    }
    let last = aligned.checked_sub(1)?;
    let interface = key.starts_with(UI_PREFIX)
        || key
            .split(['/', '\\'])
            .any(|part| ["menus", "fonts", "interface"].iter().any(|name| part.eq_ignore_ascii_case(name)));
    // Les menus et les polices gardent exactement leur échantillonnage.
    Some(if interface { 0..aligned } else { skip.min(last)..end })
}

fn write_level(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    level: u32,
    width: u32,
    height: u32,
    data: &[u8],
    format: DdsFormat,
) {
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture,
            mip_level: level,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(format.bytes_per_row(width)),
            rows_per_image: Some(format.rows(height)),
        },
        // Un mip BC1 de 2×2 occupe un bloc physique de 4×4. La copie porte
        // sur le bloc entier, le shader voit toujours les dimensions logiques.
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 }.physical_size(texture.format()),
    );
}

fn create_solid_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    rgba: [u8; 4],
) -> wgpu::BindGroup {
    let size = wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Texture par défaut (blanche)"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });

    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &rgba,
        wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
        size,
    );

    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Bind group par défaut"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_quality_starts_on_a_block_and_keeps_the_smallest_mips() {
        let levels = [32u32, 16, 8, 4, 2, 1].map(|n| (n, n, vec![0; (n.div_ceil(4).pow(2) * 8) as usize]));
        let image = dds::DdsImage::from_levels(DdsFormat::Bc1, levels.to_vec(), true);
        for skip in 0..=2 {
            assert_eq!(mip_levels(&image, "sol.dds", skip), Some(skip..6));
            assert_eq!(mip_levels(&image, "ui:sol.dds", skip), Some(0..4));
        }
        let short = dds::DdsImage::from_levels(DdsFormat::Bc1, levels[2..].to_vec(), false);
        assert_eq!(mip_levels(&short, "sol.dds", 2), Some(1..4));
        let tiny = dds::DdsImage::from_levels(DdsFormat::Bc1, levels[4..].to_vec(), false);
        assert_eq!(mip_levels(&tiny, "sol.dds", 2), None);
    }

    #[test]
    fn a_narrow_texture_keeps_the_tail_even_if_the_short_side_is_under_four() {
        let levels = [(16, 8), (8, 4), (4, 2), (2, 1), (1, 1)];
        let format = DdsFormat::Bc3;
        let mips = levels.map(|(w, h)| (w, h, vec![0; (format.bytes_per_row(w) * format.rows(h)) as usize]));
        let image = dds::DdsImage::from_levels(format, mips.to_vec(), false);
        assert_eq!(mip_levels(&image, "sol.dds", 2), Some(1..5));
        assert_eq!(mip_levels(&image, "fonts/sol.dds", 0), Some(0..2));
    }

    #[test]
    fn ui_and_fonts_keep_all_levels_even_outside_their_usual_folders() {
        let levels = [4u32, 2, 1].map(|n| (n, n, vec![0; (n * n * 4) as usize]));
        let image = dds::DdsImage::from_levels(DdsFormat::Rgba8, levels.to_vec(), true);
        for key in [r"Data\Textures\MeNuS\a", "textures/Fonts/b", "INTERFACE/c", "ui:mod/icon.dds"] {
            assert_eq!(mip_levels(&image, key, 2), Some(0..3));
        }
        assert_eq!(mip_levels(&image, "mod/icon.dds", 2), Some(2..3));
        assert_eq!(mip_levels(&image, "menus2/icon.dds", 1), Some(1..3));
    }

    #[test]
    fn block_texture_keeps_the_source_allocation_and_alpha() {
        // Un bloc DXT1 dont le premier texel est transparent.
        let mut file = vec![0u8; 128 + 8];
        file[..4].copy_from_slice(b"DDS ");
        file[4] = 124;
        file[12] = 4;
        file[16] = 4;
        file[28] = 1;
        file[76] = 32;
        file[80] = 4;
        file[84..88].copy_from_slice(b"DXT1");
        file[132] = 3;
        let first = file[128..].as_ptr();
        let prepared = prepare(file, true).unwrap();
        assert!(prepared.has_alpha());
        let PreparedTexture::Dds(image) = prepared else { panic!("blocs attendus") };
        let (w, h, pixels) = image.mip(0).unwrap();
        assert_eq!((w, h, pixels.len()), (4, 4, 8));
        assert_eq!(pixels.as_ptr(), first);
    }

    #[test]
    fn fallback_decodes_the_original_png_with_and_without_bc() {
        let pixels = [18, 51, 96, 152];
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba(pixels));
        let mut output = std::io::Cursor::new(Vec::new());
        image.write_to(&mut output, image::ImageFormat::Png).unwrap();
        for bc in [true, false] {
            let result = prepare(output.get_ref().clone(), bc);
            let Some(PreparedTexture::Rgba8 { width, height, pixels: rgba }) = result else {
                panic!("PNG non décodé");
            };
            assert_eq!((width, height), (1, 1));
            assert_eq!(rgba, pixels);
        }
    }
}
