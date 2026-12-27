//! Lecteur d'en-têtes DDS (DirectDraw Surface), le format de toutes les textures de Fallout NV.
//!
//! L'objectif n'est PAS de décoder les pixels : les données BC1/BC2/BC3/BC4/BC5 (alias DXT1/3/5,
//! ATI1/ATI2) sont exactement ce que le GPU sait échantillonner nativement. On se contente donc
//! de lire l'en-tête pour savoir *quoi* envoyer, et on transmet les blocs tels quels.
//!
//! C'est un gain important par rapport à la version précédente, qui passait tout par
//! `image::load_from_memory(...).to_rgba8()` :
//!   - une texture 1024x1024 DXT1 pèse 512 Ko sur le GPU au lieu de 4 Mo en RGBA8 (8x) ;
//!   - on évite la décompression CPU de chaque texture au chargement ;
//!   - on récupère la chaîne de mips déjà calculée dans le fichier, alors que l'ancien code
//!     n'uploadait que le niveau 0 (d'où un fort aliasing sur le sol et les objets lointains).
//!
//! Les rares textures non compressées (RGB/ARGB brut) sont converties en RGBA8, car les formats
//! d'origine (B8G8R8, 16 bits...) ne sont pas tous disponibles côté wgpu.

/// Format de pixel d'une texture décodée, indépendant de wgpu (la traduction se fait dans
/// `render::texture`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DdsFormat {
    /// DXT1 : RGB + alpha 1 bit, 8 octets par bloc de 4x4.
    Bc1,
    /// DXT3 : alpha explicite 4 bits, 16 octets par bloc.
    Bc2,
    /// DXT5 : alpha interpolé, 16 octets par bloc. Le plus courant pour les diffuses avec alpha.
    Bc3,
    /// ATI1 / BC4 : un seul canal, 8 octets par bloc.
    Bc4,
    /// ATI2 / BC5 (« 3Dc ») : deux canaux, 16 octets par bloc. Utilisé pour les normal maps.
    Bc5,
    /// Données déjà converties en RGBA8 non compressé (4 octets par pixel).
    Rgba8,
}

impl DdsFormat {
    /// Taille en octets d'un bloc compressé, ou `None` si le format n'est pas par blocs.
    fn block_bytes(self) -> Option<usize> {
        match self {
            DdsFormat::Bc1 | DdsFormat::Bc4 => Some(8),
            DdsFormat::Bc2 | DdsFormat::Bc3 | DdsFormat::Bc5 => Some(16),
            DdsFormat::Rgba8 => None,
        }
    }

    pub fn is_block_compressed(self) -> bool {
        self.block_bytes().is_some()
    }

    /// Taille totale d'un niveau de mip de dimensions données.
    fn level_size(self, width: u32, height: u32) -> usize {
        match self.block_bytes() {
            Some(block) => {
                let bx = width.div_ceil(4).max(1) as usize;
                let by = height.div_ceil(4).max(1) as usize;
                bx * by * block
            }
            None => width.max(1) as usize * height.max(1) as usize * 4,
        }
    }

    /// Nombre d'octets par ligne de données à déclarer au GPU (`bytes_per_row`). Pour un format
    /// par blocs, une « ligne » couvre 4 lignes de pixels.
    pub fn bytes_per_row(self, width: u32) -> u32 {
        match self.block_bytes() {
            Some(block) => width.div_ceil(4).max(1) * block as u32,
            None => width.max(1) * 4,
        }
    }

    /// Nombre de « lignes » de données pour une hauteur donnée (`rows_per_image`).
    pub fn rows(self, height: u32) -> u32 {
        if self.is_block_compressed() {
            height.div_ceil(4).max(1)
        } else {
            height.max(1)
        }
    }
}

/// Un niveau de la chaîne de mips, repéré par sa position dans le buffer.
#[derive(Debug, Clone, Copy)]
struct MipRange {
    width: u32,
    height: u32,
    offset: usize,
    len: usize,
}

/// Une texture DDS prête à être uploadée. `data` contient soit le fichier d'origine (formats
/// par blocs : aucune copie, on pointe dedans), soit le buffer RGBA8 issu de la conversion.
pub struct DdsImage {
    pub width: u32,
    pub height: u32,
    pub format: DdsFormat,
    /// Le fichier porte-t-il une transparence exploitable ?
    ///
    /// La question n'est pas rhétorique pour le DXT1, qui a deux modes de bloc : quatre couleurs,
    /// ou trois couleurs plus un texel entièrement transparent. Un DXT1 tout opaque et un
    /// découpage à trou se ressemblent donc comme deux gouttes d'eau vus de l'extérieur.
    ///
    /// L'en-tête ne sert à rien pour trancher : **aucune** des 10 807 textures DXT1 du jeu ne
    /// pose `DDPF_ALPHAPIXELS`, découpages compris. S'y fier faisait tomber dans l'opaque les
    /// frondaisons (90 % de texels troués), les décalques de fissure des routes (74 %) et les
    /// charpentes ajourées (65 %), qui se dessinaient alors cernées d'un rectangle noir.
    ///
    /// Seules les données tranchent : on regarde si le niveau 0 contient réellement un texel
    /// transparent. 10 611 des 10 807 DXT1 n'en ont aucun — la mesure est donc franche, et un
    /// faux positif ne coûte qu'une passe de mélange inutile là où un faux négatif se voit.
    pub has_alpha: bool,
    data: Vec<u8>,
    mips: Vec<MipRange>,
    faces: usize,
    /// Avant [`Self::trim`] : le plus grand côté, les octets de tous les niveaux, et si l'image est
    /// pleine à quelques trous près. Les niveaux gardés ne le diraient plus.
    trimmed: Option<(u32, usize, bool)>,
    /// Les blocs restent la référence sur CPU. Seul le transfert exige du RGBA.
    unpack: bool,
}

/// L'alpha des seize texels d'un bloc DXT3 (quatre bits chacun) ou DXT5 (deux bornes et leur rampe).
fn block_alpha(format: DdsFormat, block: &[u8]) -> [u8; 16] {
    if format == DdsFormat::Bc2 {
        return std::array::from_fn(|i| (block[i / 2] >> (4 * (i % 2)) & 15) * 17);
    }
    let (a, b) = (u32::from(block[0]), u32::from(block[1]));
    let codes = block[2..8].iter().rev().fold(0u64, |sum, &byte| sum << 8 | u64::from(byte));
    std::array::from_fn(|i| match (codes >> (3 * i) & 7) as u32 {
        0 => a as u8,
        1 => b as u8,
        c if a > b => (((8 - c) * a + (c - 1) * b) / 7) as u8,
        6 => 0,
        7 => 255,
        c => (((6 - c) * a + (c - 1) * b) / 5) as u8,
    })
}

impl DdsImage {
    /// Une image fabriquée par le moteur plutôt que lue : ses niveaux de mip, du plus grand au
    /// plus petit, déjà dans le `format` voulu.
    pub fn from_levels(format: DdsFormat, levels: Vec<(u32, u32, Vec<u8>)>, has_alpha: bool) -> Self {
        let (width, height) = levels.first().map_or((0, 0), |l| (l.0, l.1));
        let rest = levels.iter().skip(1).map(|level| level.2.len()).sum();
        let mut data = Vec::new();
        let mut mips = Vec::with_capacity(levels.len());
        for (w, h, bytes) in levels {
            mips.push(MipRange { width: w, height: h, offset: data.len(), len: bytes.len() });
            if mips.len() == 1 {
                // Le plus grand niveau est déjà à nous. Réserver la suite sans doubler sa capacité.
                data = bytes;
                data.reserve_exact(rest);
            } else {
                data.extend_from_slice(&bytes);
            }
        }
        Self { width, height, format, has_alpha, data, mips, faces: 1, trimmed: None, unpack: false }
    }

    /// Conserver la chaîne DXT pour le relief, la teinte et les masques. Les
    /// formats à un et deux canaux ne font pas partie de ce décodeur.
    pub fn for_upload(mut self, supports_bc: bool) -> Option<Self> {
        self.unpack = !supports_bc && self.format.is_block_compressed();
        if self.unpack && !matches!(self.format, DdsFormat::Bc1 | DdsFormat::Bc2 | DdsFormat::Bc3) {
            return None;
        }
        Some(self)
    }

    pub fn upload_format(&self) -> DdsFormat {
        if self.unpack { DdsFormat::Rgba8 } else { self.format }
    }

    pub fn upload_size(&self, w: u32, h: u32) -> usize {
        self.upload_format().level_size(w, h)
    }

    /// Le plus grand côté de l'image d'origine et les octets de tous ses niveaux.
    pub fn whole(&self) -> (u32, usize) {
        match self.trimmed {
            Some((side, bytes, _)) => (side, bytes),
            None => (self.width.max(self.height), self.mips.iter().map(|m| self.upload_size(m.width, m.height)).sum()),
        }
    }

    /// Ne garde que les niveaux à partir de `first`, et rend la mémoire des autres.
    pub fn trim(&mut self, first: u32) {
        let first = first as usize;
        if first == 0 || first >= self.mips.len() || self.is_cube() {
            return;
        }
        let (side, bytes) = self.whole();
        self.trimmed = Some((side, bytes, self.is_pierced()));
        let from = self.mips[first].offset;
        self.data = self.data[from..].to_vec();
        self.mips.drain(..first);
        for mip in &mut self.mips {
            mip.offset -= from;
        }
        (self.width, self.height) = (self.mips[0].width, self.mips[0].height);
    }

    pub fn mip_count(&self) -> u32 {
        (self.mips.len() / self.faces) as u32
    }

    /// Dimensions et octets d'un niveau de mip.
    pub fn mip(&self, level: usize) -> Option<(u32, u32, &[u8])> {
        self.face_mip(0, level)
    }

    /// La correction de couverture ne modifie que les mips des diffuses 2D.
    pub(crate) fn mip_mut(&mut self, level: usize) -> Option<&mut [u8]> {
        if self.is_cube() { return None; }
        let m = self.mips.get(level)?;
        self.data.get_mut(m.offset..m.offset + m.len)
    }

    /// Une image pleine, à quelques trous francs près : neuf texels sur dix sont opaques, et presque
    /// aucun ne tombe entre les deux. Le DXT1 n'est pas concerné, `has_alpha` répond déjà pour lui.
    pub fn is_pierced(&self) -> bool {
        if let Some((_, _, pierced)) = self.trimmed {
            return pierced;
        }
        if !matches!(self.format, DdsFormat::Bc2 | DdsFormat::Bc3) || self.is_cube() {
            return false;
        }
        let Some((_, _, blocks)) = self.mip(0) else { return false };
        let blocks = blocks.chunks_exact(16);
        let total = blocks.len() * 16;
        let (mut not_full, mut between) = (0, 0);
        for block in blocks {
            // En DXT3, tous les alphas peuvent être au maximum. En DXT5,
            // seize indices nuls reprennent la première borne. Avec deux
            // bornes opaques, seule la palette décroissante exclut le zéro.
            let opaque = match self.format {
                DdsFormat::Bc2 => block[..8] == [255; 8],
                _ => block[0] >= 230 && (block[2..8] == [0; 6] || (block[0] > block[1] && block[1] >= 230)),
            };
            if opaque {
                continue;
            }
            for alpha in block_alpha(self.format, block) {
                not_full += usize::from(alpha < 230);
                between += usize::from((26..230).contains(&alpha));
            }
            // Même une fin entièrement opaque ne rattraperait plus ces pixels.
            if not_full > total / 10 || between > total / 33 {
                return false;
            }
        }
        total > 0
    }

    pub fn is_cube(&self) -> bool {
        self.faces == 6
    }

    /// Ordre DDS et WebGPU, +X, −X, +Y, −Y, +Z, −Z. Chaque face a sa chaîne complète.
    pub fn face_mip(&self, face: usize, level: usize) -> Option<(u32, u32, &[u8])> {
        let count = self.mip_count() as usize;
        if face >= self.faces || level >= count {
            return None;
        }
        let m = self.mips.get(face * count + level)?;
        Some((m.width, m.height, &self.data[m.offset..m.offset + m.len]))
    }
}

// --- En-tête DDS ---------------------------------------------------------------------------

const MAGIC: &[u8; 4] = b"DDS ";
const HEADER_SIZE: usize = 124;
const PIXELFORMAT_OFFSET: usize = 4 + 72; // magic + les 18 premiers u32 de l'en-tête

// DDS_HEADER.dwCaps2 (Microsoft, DDS Cube Map Example).
const DDSCAPS2_CUBEMAP: u32 = 0x200;
const ALL_FACES: u32 = 0xfc00;
const DDPF_ALPHAPIXELS: u32 = 0x1;
const DDPF_FOURCC: u32 = 0x4;
const DDPF_RGB: u32 = 0x40;
const DDPF_LUMINANCE: u32 = 0x2_0000;

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let b = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Ce niveau de mip DXT1 contient-il au moins un texel entièrement transparent ?
///
/// Un bloc DXT1 commence par ses deux couleurs de référence en RGB565. Leur ordre est porteur de
/// sens : `c0 > c1` désigne le mode à quatre couleurs, tout opaque ; `c0 <= c1` le mode à trois
/// couleurs, où le code 3 ne désigne plus une couleur mais un texel transparent. Un bloc en mode
/// trois couleurs n'a donc de trou que s'il emploie effectivement ce code.
///
/// Les seize codes tiennent dans un `u32`, deux bits chacun. `bits & (bits >> 1)` met à 1 le bit
/// de poids faible de chaque paire dont les deux bits valent 1 — c'est-à-dire du code 3 ; le
/// masque ne garde ensuite que les positions paires, celles des poids faibles.
pub(crate) fn bc1_punches_a_hole(level: &[u8]) -> bool {
    const BLOCK: usize = 8;
    const LOW_BITS: u32 = 0x5555_5555;

    level.chunks_exact(BLOCK).any(|b| {
        let c0 = u16::from_le_bytes([b[0], b[1]]);
        let c1 = u16::from_le_bytes([b[2], b[3]]);
        if c0 > c1 {
            return false;
        }
        let codes = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        codes & (codes >> 1) & LOW_BITS != 0
    })
}

/// Parse un fichier .dds. Renvoie `None` si ce n'est pas un DDS ou si le format de pixel n'est
/// pas géré — l'appelant retombe alors sur la texture par défaut plutôt que d'échouer.
pub fn parse(mut bytes: Vec<u8>) -> Option<DdsImage> {
    parse_or_keep(&mut bytes, true)
}

/// Réutilise le tampon du fichier pour les blocs BC. En cas d'échec, les octets
/// restent intacts pour que l'appelant puisse essayer un autre décodeur.
pub fn parse_or_keep(bytes: &mut Vec<u8>, supports_bc: bool) -> Option<DdsImage> {
    if bytes.len() < 4 + HEADER_SIZE || &bytes[0..4] != MAGIC {
        return None;
    }

    let height = u32_at(bytes, 12)?;
    let width = u32_at(bytes, 16)?;
    let mip_count_field = u32_at(bytes, 28)?;

    let pf_flags = u32_at(bytes, PIXELFORMAT_OFFSET + 4)?;
    let four_cc = bytes.get(PIXELFORMAT_OFFSET + 8..PIXELFORMAT_OFFSET + 12)?;
    // Disposition de `DDS_PIXELFORMAT` : dwSize, dwFlags, dwFourCC, dwRGBBitCount, puis les
    // quatre masques. Le fourCC occupe quatre octets, pas huit.
    let rgb_bit_count = u32_at(bytes, PIXELFORMAT_OFFSET + 12)?;
    let r_mask = u32_at(bytes, PIXELFORMAT_OFFSET + 16)?;
    let g_mask = u32_at(bytes, PIXELFORMAT_OFFSET + 20)?;
    let b_mask = u32_at(bytes, PIXELFORMAT_OFFSET + 24)?;
    let a_mask = u32_at(bytes, PIXELFORMAT_OFFSET + 28)?;

    let caps2 = u32_at(bytes, 112)?;
    let faces = if caps2 & DDSCAPS2_CUBEMAP != 0 {
        // Les anciens DDS tolèrent un cube partiel. Une vue Cube exige six faces carrées.
        if caps2 & ALL_FACES != ALL_FACES || width != height {
            return None;
        }
        6
    } else {
        1
    };
    if width == 0 || height == 0 || width > 65536 || height > 65536 {
        return None;
    }

    // Un `mipMapCount` à 0 signifie « une seule image ». On borne aussi par la taille : une
    // chaîne complète va jusqu'au mip 1x1, pas au-delà.
    let max_levels = 32 - width.max(height).leading_zeros();
    let mip_count = mip_count_field.clamp(1, max_levels.max(1));

    if faces == 6 && mip_count_field > max_levels { return None; }
    if pf_flags & DDPF_FOURCC != 0 {
        // Sans prise en charge des blocs, laisser le fichier entier au
        // décodeur logiciel. Les atlas 16 bits n'ont pas besoin de BC.
        if !supports_bc {
            return None;
        }
        let mut start = 4 + HEADER_SIZE;
        let format = match four_cc {
            b"DXT1" => DdsFormat::Bc1,
            b"DXT2" | b"DXT3" => DdsFormat::Bc2,
            b"DXT4" | b"DXT5" => DdsFormat::Bc3,
            b"ATI1" | b"BC4U" => DdsFormat::Bc4,
            b"ATI2" | b"BC5U" => DdsFormat::Bc5,
            // Les packs DDS récents peuvent ranger les mêmes blocs sous un en-tête DX10.
            // Le repli RGB perd les trous du BC1 et ne lit que le premier niveau.
            b"DX10" if caps2 == 0 => {
                let info = bytes.get(start..start + 20)?;
                // Une seule image 2D, sans cube, avec alpha inconnu ou direct.
                if u32_at(info, 4)? != 3 || u32_at(info, 8)? != 0 || u32_at(info, 12)? != 1 || u32_at(info, 16)? > 1 {
                    return None;
                }
                start += 20;
                // DXGI_FORMAT_BC{1,2,3}_UNORM et leurs variantes sRGB.
                match u32_at(info, 0)? {
                    71 | 72 => DdsFormat::Bc1,
                    74 | 75 => DdsFormat::Bc2,
                    77 | 78 => DdsFormat::Bc3,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let mut mips = compute_mips(format, width, height, mip_count, start, bytes.len())?;
        if faces == 6 {
            let count = mip_count as usize;
            if mips.len() != count {
                return None;
            }
            let end = mips.last()?;
            let stride = end.offset + end.len - start;
            if stride.checked_mul(6)? > bytes.len() - start {
                return None;
            }
            for face in 1..6 {
                for level in 0..count {
                    let mut mip = mips[level];
                    mip.offset += face * stride;
                    mips.push(mip);
                }
            }
        }
        // DXT3 et DXT5 rangent un canal alpha explicite dans chaque bloc : ils en ont un par
        // construction. Pour le DXT1, il faut aller regarder les blocs. Voir `has_alpha`.
        let has_alpha = match format {
            DdsFormat::Bc2 | DdsFormat::Bc3 => true,
            DdsFormat::Bc1 => mips
                .first()
                .is_some_and(|m| bc1_punches_a_hole(&bytes[m.offset..m.offset + m.len])),
            _ => false,
        };
        let data = std::mem::take(bytes);
        return Some(DdsImage { width, height, format, has_alpha, data, mips, faces, trimmed: None, unpack: false });
    }

    // --- Formats non compressés : conversion en RGBA8 ---
    if pf_flags & (DDPF_RGB | DDPF_LUMINANCE) == 0 {
        return None;
    }

    let bytes_per_pixel = (rgb_bit_count / 8) as usize;
    if !(1..=4).contains(&bytes_per_pixel) {
        return None;
    }

    let has_alpha = pf_flags & DDPF_ALPHAPIXELS != 0;
    let is_luminance = pf_flags & DDPF_LUMINANCE != 0;

    let mut rgba = Vec::new();
    let mut mips = Vec::with_capacity(mip_count as usize);
    let mut src_offset = 4 + HEADER_SIZE;

    for index in 0..mip_count * faces as u32 {
        let level = index % mip_count;
        let w = (width >> level).max(1);
        let h = (height >> level).max(1);
        let src_len = w as usize * h as usize * bytes_per_pixel;
        let src = bytes.get(src_offset..src_offset + src_len)?;

        let dst_offset = rgba.len();
        rgba.reserve(w as usize * h as usize * 4);
        for px in src.chunks_exact(bytes_per_pixel) {
            let (r, g, b, a) = if is_luminance {
                let l = px[0];
                (l, l, l, if bytes_per_pixel > 1 { px[1] } else { 255 })
            } else if bytes_per_pixel >= 2 {
                // Les masques disent où sont R/G/B. FNV utilise B8G8R8(A8) pour les textures, et
                // A4R4G4B4 — deux octets par pixel — pour les atlas de polices : c'est la seule
                // chose qu'on lise en 16 bits, et sans elle tout le texte de l'interface manque.
                let value = px
                    .iter()
                    .enumerate()
                    .fold(0u32, |acc, (i, &byte)| acc | (byte as u32) << (8 * i));
                (
                    extract_channel(value, r_mask),
                    extract_channel(value, g_mask),
                    extract_channel(value, b_mask),
                    if has_alpha && a_mask != 0 { extract_channel(value, a_mask) } else { 255 },
                )
            } else {
                (px[0], px[0], px[0], 255)
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }

        mips.push(MipRange {
            width: w,
            height: h,
            offset: dst_offset,
            len: rgba.len() - dst_offset,
        });
        src_offset += src_len;
    }

    Some(DdsImage { width, height, format: DdsFormat::Rgba8, has_alpha, data: rgba, mips, faces, trimmed: None, unpack: false })
}

/// Extrait un canal 8 bits d'un pixel packé, d'après son masque.
fn extract_channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let width = mask.count_ones();
    let raw = (value & mask) >> shift;
    match width {
        8 => raw as u8,
        0 => 0,
        // Remise à l'échelle sur 8 bits pour les formats 16 bits (R5G6B5, A1R5G5B5...).
        w => ((raw * 255) / ((1u32 << w) - 1)) as u8,
    }
}

/// Découpe le buffer d'un DDS compressé en niveaux de mips. Renvoie `None` si le fichier est
/// tronqué avant la fin de la chaîne annoncée.
fn compute_mips(
    format: DdsFormat,
    width: u32,
    height: u32,
    mip_count: u32,
    mut offset: usize,
    total_len: usize,
) -> Option<Vec<MipRange>> {
    let mut mips = Vec::with_capacity(mip_count as usize);
    for level in 0..mip_count {
        let w = (width >> level).max(1);
        let h = (height >> level).max(1);
        let len = format.level_size(w, h);
        if offset + len > total_len {
            // Fichier tronqué : on garde les niveaux complets déjà lus plutôt que de tout jeter.
            break;
        }
        mips.push(MipRange { width: w, height: h, offset, len });
        offset += len;
    }
    (!mips.is_empty()).then_some(mips)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bloc DXT1 en mode quatre couleurs (`c0 > c1`), donc entièrement opaque.
    const OPAQUE_BLOCK: [u8; 8] = [0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    /// Bloc DXT1 en mode trois couleurs (`c0 <= c1`) dont le premier texel emploie le code 3 :
    /// c'est le texel transparent.
    const HOLED_BLOCK: [u8; 8] = [0x00, 0x00, 0xFF, 0xFF, 0x03, 0x00, 0x00, 0x00];
    /// Mode trois couleurs, mais sans jamais employer le code 3 : aucun trou malgré l'ordre des
    /// couleurs. C'est ce cas qui interdit de conclure du seul en-tête de bloc.
    const RAMP_BLOCK: [u8; 8] = [0x00, 0x00, 0xFF, 0xFF, 0x55, 0x55, 0x55, 0x55];

    /// Fabrique un DDS minimal avec un fourCC donné et `mip_count` niveaux, rempli de blocs
    /// opaques.
    fn build_dds(four_cc: &[u8; 4], width: u32, height: u32, mip_count: u32, payload: usize) -> Vec<u8> {
        let filler: Vec<u8> = OPAQUE_BLOCK.iter().copied().cycle().take(payload).collect();
        build_dds_with(four_cc, width, height, mip_count, &filler, DDPF_FOURCC)
    }

    /// Même chose, mais avec des données de pixels et des drapeaux imposés.
    fn build_dds_with(
        four_cc: &[u8; 4],
        width: u32,
        height: u32,
        mip_count: u32,
        payload: &[u8],
        pf_flags: u32,
    ) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(MAGIC);
        let mut header = vec![0u8; HEADER_SIZE];
        header[0..4].copy_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
        header[8..12].copy_from_slice(&height.to_le_bytes());
        header[12..16].copy_from_slice(&width.to_le_bytes());
        header[24..28].copy_from_slice(&mip_count.to_le_bytes());
        // Pixel format : offset 72 dans l'en-tête (= PIXELFORMAT_OFFSET - 4).
        header[72..76].copy_from_slice(&32u32.to_le_bytes()); // dwSize
        header[76..80].copy_from_slice(&pf_flags.to_le_bytes());
        header[80..84].copy_from_slice(four_cc);
        f.extend_from_slice(&header);
        f.extend_from_slice(payload);
        f
    }

    #[test]
    fn cube_faces_have_independent_mip_chains() {
        let mut dds = build_dds(b"DXT1", 8, 8, 2, 6 * 40);
        dds[112..116].copy_from_slice(&0xfe00u32.to_le_bytes());
        for i in 0..6 {
            dds[128 + i * 40] = i as u8;
            dds[160 + i * 40] = i as u8 + 10;
        }
        let cube = parse(dds.clone()).unwrap();
        assert!(cube.is_cube());
        assert_eq!(cube.mip_count(), 2);
        for i in 0..6 {
            assert_eq!(cube.face_mip(i, 0).unwrap().2[0], i as u8);
            assert_eq!(cube.face_mip(i, 1).unwrap().2[0], i as u8 + 10);
        }
        assert!(cube.face_mip(6, 0).is_none());
        assert!(cube.mip(2).is_none());
        assert!(parse(dds[..dds.len()-1].to_vec()).is_none());
        dds[112..116].copy_from_slice(&0x7e00u32.to_le_bytes());
        assert!(parse(dds).is_none());
    }

    /// Un DXT1 n'a de transparence que si ses blocs en contiennent vraiment. L'en-tête ne dit
    /// rien : aucune texture du jeu ne pose `DDPF_ALPHAPIXELS`, découpages compris — s'y fier
    /// cernait les frondaisons et les décalques de route d'un rectangle noir.
    #[test]
    fn dxt1_alpha_is_read_from_the_blocks_not_the_header() {
        let cases = [
            (OPAQUE_BLOCK, false, "mode quatre couleurs"),
            (RAMP_BLOCK, false, "mode trois couleurs sans code 3"),
            (HOLED_BLOCK, true, "mode trois couleurs avec un texel troué"),
        ];
        for (block, expected, what) in cases {
            // Un seul bloc troué au milieu de blocs opaques doit suffire à se faire remarquer.
            let mut payload = OPAQUE_BLOCK.to_vec();
            payload.extend_from_slice(&block);
            payload.extend_from_slice(&OPAQUE_BLOCK);
            payload.extend_from_slice(&OPAQUE_BLOCK);
            let img = parse(build_dds_with(b"DXT1", 8, 8, 1, &payload, DDPF_FOURCC)).expect("DXT1 lisible");
            assert_eq!(img.has_alpha, expected, "{what}");
        }
    }

    /// La transparence ne se cherche que dans le niveau 0 : les mips suivants sont des données de
    /// pixels comme les autres, pas des blocs à interpréter deux fois.
    #[test]
    fn dxt1_alpha_ignores_the_lower_mips() {
        // 8x8 : mip0 = 4 blocs, puis un bloc par niveau. On troue le mip 1, pas le mip 0.
        let mut payload: Vec<u8> = OPAQUE_BLOCK.iter().copied().cycle().take(32).collect();
        payload.extend_from_slice(&HOLED_BLOCK);
        payload.extend_from_slice(&OPAQUE_BLOCK);
        let img = parse(build_dds_with(b"DXT1", 8, 8, 3, &payload, DDPF_FOURCC)).expect("DXT1 lisible");
        assert!(!img.has_alpha, "seul le niveau 0 décide");
    }

    /// DXT3 et DXT5 rangent un canal alpha explicite dans chaque bloc : il existe toujours, que
    /// l'en-tête le déclare ou non.
    #[test]
    fn block_formats_with_an_explicit_alpha_always_have_one() {
        for four_cc in [b"DXT3", b"DXT5"] {
            let img = parse(build_dds(four_cc, 8, 8, 1, 64)).expect("format lisible");
            assert!(
                img.has_alpha,
                "{} porte un alpha par bloc",
                std::str::from_utf8(four_cc).unwrap()
            );
        }
    }

    /// Une tôle à trous francs est une découpe ; un verre, ou une affiche à demi effacée, non.
    #[test]
    fn a_pierced_sheet_is_not_a_glass() {
        let block = |a: u8, b: u8| [a, b, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let image = |holes: usize, glass: usize| {
            let mut payload = Vec::new();
            for i in 0..64 {
                payload.extend(if i < holes { block(0, 0) } else if i < holes + glass { block(128, 0) } else { block(255, 0) });
            }
            parse(build_dds_with(b"DXT5", 32, 32, 1, &payload, DDPF_FOURCC)).unwrap().is_pierced()
        };
        assert!(image(2, 0) && image(0, 0));
        assert!(!image(0, 4), "6 % de texels à demi transparents");
        assert!(!image(16, 0), "un quart de trous : le jeu a voulu autre chose");
        assert_eq!(block_alpha(DdsFormat::Bc3, &[255, 0, 0b10_001_000, 0, 0, 0, 0, 0])[..3], [255, 0, 218]);
    }

    #[test]
    fn the_last_block_can_put_a_sheet_over_either_limit() {
        for format in [DdsFormat::Bc2, DdsFormat::Bc3] {
            let pierced = |holes, glass| {
                let mut bytes = Vec::new();
                for i in (0..330).rev() {
                    let alpha = if i < glass { 136 } else if i < holes + glass { 0 } else { 255 };
                    let mut block = [0; 16];
                    if format == DdsFormat::Bc2 {
                        block[..8].fill(alpha);
                    } else {
                        block[0] = alpha;
                    }
                    bytes.extend(block);
                }
                DdsImage::from_levels(format, vec![(132, 40, bytes)], true).is_pierced()
            };
            assert!(pierced(23, 10));
            assert!(!pierced(24, 10));
            assert!(!pierced(22, 11));
        }
    }

    #[test]
    fn equal_dxt5_endpoints_can_still_hide_a_hole() {
        // Deux bornes à 255 et partout le code 6, transparent dans cette palette.
        let alpha = (0..16).fold(0xffffu64, |bits, i| bits | (6 << (16 + 3 * i)));
        let mut block = vec![0; 16];
        block[..8].copy_from_slice(&alpha.to_le_bytes());
        let image = DdsImage::from_levels(DdsFormat::Bc3, vec![(4, 4, block)], true);
        assert!(!image.is_pierced());
    }

    #[test]
    fn generated_levels_keep_the_first_buffer_when_the_chain_fits() {
        for tail in [false, true] {
            let mut first = Vec::with_capacity(40);
            first.resize(32, 3);
            let start = first.as_ptr();
            let mut levels = vec![(8, 8, first)];
            if tail {
                levels.push((4, 4, vec![7; 8]));
            }
            let image = DdsImage::from_levels(DdsFormat::Bc1, levels, false);
            let (w, h, large) = image.mip(0).unwrap();
            assert_eq!(large.as_ptr(), start);
            assert_eq!((w, h, large), (8, 8, &[3; 32][..]));
            assert_eq!(image.mip(1), tail.then_some((4, 4, &[7; 8][..])));
        }
    }

    #[test]
    fn parses_dxt1_mip_chain() {
        // 8x8 DXT1 : mip0 = 2x2 blocs * 8 = 32 o, mip1 (4x4) = 8 o, mip2 (2x2) = 8 o, mip3 = 8 o.
        let bytes = build_dds(b"DXT1", 8, 8, 4, 32 + 8 + 8 + 8);
        let img = parse(bytes).expect("DXT1 doit être reconnu");
        assert_eq!(img.format, DdsFormat::Bc1);
        assert_eq!((img.width, img.height), (8, 8));
        assert_eq!(img.mip_count(), 4);
        let (w, h, data) = img.mip(0).unwrap();
        assert_eq!((w, h, data.len()), (8, 8, 32));
        let (w, h, data) = img.mip(3).unwrap();
        assert_eq!((w, h, data.len()), (1, 1, 8), "le dernier mip reste un bloc complet");
    }

    #[test]
    fn dx10_keeps_the_cutout_and_the_whole_mip_chain() {
        let mut bytes = build_dds(b"DX10", 8, 8, 4, 0);
        for word in [72u32, 3, 0, 1, 1] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(HOLED_BLOCK);
        bytes.extend(OPAQUE_BLOCK.repeat(6));
        let image = parse(bytes).expect("BC1 sRGB, une seule image 2D");
        assert_eq!((image.format, image.mip_count(), image.has_alpha), (DdsFormat::Bc1, 4, true));
        assert_eq!(&image.mip(0).unwrap().2[..8], &HOLED_BLOCK);
        assert_eq!(image.mip(3), Some((1, 1, OPAQUE_BLOCK.as_slice())));
    }

    #[test]
    fn dxt5_blocks_are_16_bytes() {
        let bytes = build_dds(b"DXT5", 4, 4, 1, 16);
        let img = parse(bytes).expect("DXT5 doit être reconnu");
        assert_eq!(img.format, DdsFormat::Bc3);
        assert_eq!(img.mip(0).unwrap().2.len(), 16);
    }

    #[test]
    fn truncated_file_keeps_complete_levels() {
        // On annonce 4 mips mais on ne fournit que de quoi en remplir 1.
        let bytes = build_dds(b"DXT1", 8, 8, 4, 32);
        let img = parse(bytes).expect("un fichier tronqué doit rester exploitable");
        assert_eq!(img.mip_count(), 1, "seuls les niveaux complets sont conservés");
    }

    #[test]
    fn rejects_non_dds() {
        assert!(parse(b"pas du tout un DDS, juste du texte".to_vec()).is_none());
    }

    #[test]
    fn a_gpu_without_bc_keeps_compressed_bytes_for_the_software_decoder() {
        let mut bytes = build_dds(b"DXT1", 4, 4, 1, 8);
        let original = bytes.clone();
        assert!(parse_or_keep(&mut bytes, false).is_none());
        assert_eq!(bytes, original);
        assert_eq!(parse(bytes).unwrap().format, DdsFormat::Bc1);
    }

    #[test]
    fn rejects_unknown_fourcc() {
        // En-tête DX10 inconnu. Conserver les octets pour un autre décodeur.
        let bytes = build_dds(b"DX10", 4, 4, 1, 64);
        let mut input = bytes.clone();
        assert!(parse_or_keep(&mut input, true).is_none());
        assert_eq!(input, bytes);
    }

    /// Les atlas de polices du jeu sont en A4R4G4B4 : deux octets par pixel, quatre bits par
    /// canal. C'est le seul format 16 bits que FNV emploie, et il faut le développer en RGBA8
    /// parce qu'aucun équivalent n'est garanti côté GPU.
    #[test]
    fn expands_sixteen_bit_pixels_from_their_masks() {
        let mut f = Vec::new();
        f.extend_from_slice(MAGIC);
        let mut header = vec![0u8; HEADER_SIZE];
        header[8..12].copy_from_slice(&1u32.to_le_bytes()); // hauteur
        header[12..16].copy_from_slice(&1u32.to_le_bytes()); // largeur
        header[24..28].copy_from_slice(&1u32.to_le_bytes()); // un seul niveau
        header[72..76].copy_from_slice(&32u32.to_le_bytes());
        header[76..80].copy_from_slice(&(DDPF_RGB | DDPF_ALPHAPIXELS).to_le_bytes());
        // Champs de `DDS_PIXELFORMAT`, qui commence 72 octets après le début de l'en-tête :
        // dwSize (72), dwFlags (76), dwFourCC (80), dwRGBBitCount (84), puis les masques.
        header[84..88].copy_from_slice(&16u32.to_le_bytes()); // bits par pixel
        header[88..92].copy_from_slice(&0x0F00u32.to_le_bytes()); // rouge
        header[92..96].copy_from_slice(&0x00F0u32.to_le_bytes()); // vert
        header[96..100].copy_from_slice(&0x000Fu32.to_le_bytes()); // bleu
        header[100..104].copy_from_slice(&0xF000u32.to_le_bytes()); // alpha
        f.extend_from_slice(&header);
        f.extend_from_slice(&0x8F30u16.to_le_bytes()); // A=8, R=F, G=3, B=0

        let plain = parse_or_keep(&mut f, false).expect("un atlas 16 bits se lit aussi sans BC");
        let img = parse(f).expect("un A4R4G4B4 doit être développé en RGBA8");
        assert_eq!(plain.mip(0), img.mip(0));
        assert_eq!(img.format, DdsFormat::Rgba8);
        // Chaque canal est remis à l'échelle sur 8 bits : 0xF -> 255, 0x3 -> 51, 0x8 -> 136.
        assert_eq!(img.mip(0).unwrap().2, [255, 51, 0, 136]);
    }

    #[test]
    fn bytes_per_row_matches_block_layout() {
        assert_eq!(DdsFormat::Bc1.bytes_per_row(8), 16); // 2 blocs * 8 o
        assert_eq!(DdsFormat::Bc3.bytes_per_row(8), 32); // 2 blocs * 16 o
        assert_eq!(DdsFormat::Bc1.rows(8), 2);
        assert_eq!(DdsFormat::Rgba8.bytes_per_row(8), 32);
        // Dimension non multiple de 4 : on arrondit au bloc supérieur.
        assert_eq!(DdsFormat::Bc1.bytes_per_row(5), 16);
    }
}
