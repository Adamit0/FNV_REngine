//! Les images d'une vidéo Bink 1.
//!
//! Une image est trois plans — luminance pleine résolution, puis les deux chrominances à demi
//! résolution — et chaque plan est un damier de blocs 8x8. Un bloc dit d'abord **ce qu'il est** :
//!
//! - `SKIP` : le même qu'à l'image précédente. C'est l'immense majorité d'un plan fixe ;
//! - `MOTION` : celui de l'image précédente, décalé — un panoramique ne coûte qu'un vecteur ;
//! - `RESIDUE` / `INTER` : décalé, plus une correction (brute, ou en DCT) ;
//! - `INTRA` : codé pour lui-même en DCT, comme un bloc JPEG ;
//! - `FILL`, `PATTERN`, `RUN`, `RAW` : une couleur, deux couleurs en motif, des plages, du brut ;
//! - `SCALED` : un bloc 16x16 décrit à demi résolution, pour les grands aplats.
//!
//! Les valeurs dont les blocs ont besoin ne sont pas entrelacées avec eux : elles sont groupées
//! par nature en neuf **paquets** (types, couleurs, vecteurs, coefficients continus…), chacun
//! compressé à part, et rechargés ligne de blocs par ligne de blocs à mesure qu'ils s'épuisent.
//! C'est ce qui rend le format si rapide à décoder : chaque paquet a sa propre statistique.

use std::sync::OnceLock;

use super::Bits;
use super::tables::{INTER_QUANT, INTRA_QUANT, PATTERNS, SCAN, TREE_BITS, TREE_LENS};

// Types de blocs.
const SKIP: i32 = 0;
const SCALED: i32 = 1;
const MOTION: i32 = 2;
const RUN: i32 = 3;
const RESIDUE: i32 = 4;
const INTRA: i32 = 5;
const FILL: i32 = 6;
const INTER: i32 = 7;
const PATTERN: i32 = 8;
const RAW: i32 = 9;

// Les neuf paquets, dans l'ordre où le flux les recharge.
const SRC_BLOCK_TYPES: usize = 0;
const SRC_SUB_BLOCK_TYPES: usize = 1;
const SRC_COLORS: usize = 2;
const SRC_PATTERN: usize = 3;
const SRC_X_OFF: usize = 4;
const SRC_Y_OFF: usize = 5;
const SRC_INTRA_DC: usize = 6;
const SRC_INTER_DC: usize = 7;
const SRC_RUN: usize = 8;
const SOURCES: usize = 9;

/// Bits du premier coefficient continu d'une ligne ; les suivants sont des écarts.
const DC_START_BITS: u32 = 11;

/// Longueur des plages dans le paquet des types de blocs : codes 12 à 15.
const RLE_LENGTHS: [usize; 4] = [4, 8, 12, 32];

type Result<T> = std::result::Result<T, String>;

/// Un arbre de Huffman décodé en table : on lit `bits` bits d'un coup, et la case donne la
/// feuille et la longueur réelle du code.
struct Vlc {
    bits: u32,
    table: Vec<(u8, u8)>,
}

/// Les seize arbres du format, construits une fois pour toutes.
fn vlcs() -> &'static [Vlc; 16] {
    static VLCS: OnceLock<[Vlc; 16]> = OnceLock::new();
    VLCS.get_or_init(|| {
        std::array::from_fn(|t| {
            // Les longueurs sont rangées par ordre croissant : la dernière est la plus longue.
            let bits = TREE_LENS[t][15] as u32;
            let mut table = vec![(0u8, 0u8); 1 << bits];
            for symbol in 0..16 {
                let len = TREE_LENS[t][symbol] as u32;
                let code = TREE_BITS[t][symbol] as usize;
                // Codes lus poids faible en tête : toutes les cases qui commencent par ce code
                // désignent cette feuille, quels que soient les bits qui suivent.
                for high in 0..(1usize << (bits - len)) {
                    table[code | (high << len)] = (symbol as u8, len as u8);
                }
            }
            Vlc { bits, table }
        })
    })
}

/// Un arbre tel qu'un paquet le déclare : l'un des seize, et l'ordre de ses feuilles.
#[derive(Debug, Clone, Copy, Default)]
struct Tree {
    vlc: usize,
    symbols: [u8; 16],
}

impl Tree {
    #[inline]
    fn read(&self, bits: &mut Bits) -> i32 {
        let vlc = &vlcs()[self.vlc];
        let (leaf, len) = vlc.table[bits.peek(vlc.bits) as usize];
        bits.skip(len as usize);
        self.symbols[leaf as usize] as i32
    }

    /// Lit la déclaration d'un arbre : son numéro, puis l'ordre de ses feuilles, soit donné en
    /// tête de liste, soit obtenu en fusionnant des listes deux à deux.
    fn parse(bits: &mut Bits) -> Result<Self> {
        if bits.left() < 4 {
            return Err("arbre tronqué".into());
        }
        let mut tree = Tree { vlc: bits.read(4) as usize, symbols: [0; 16] };
        if tree.vlc == 0 {
            tree.symbols = std::array::from_fn(|i| i as u8);
            return Ok(tree);
        }
        if bits.bit() {
            let mut seen = [false; 16];
            let mut len = bits.read(3) as usize;
            for i in 0..=len {
                let s = bits.read(4) as u8;
                tree.symbols[i] = s;
                seen[s as usize] = true;
            }
            for (i, &already) in seen.iter().enumerate() {
                if len >= 15 {
                    break;
                }
                if !already {
                    len += 1;
                    tree.symbols[len] = i as u8;
                }
            }
        } else {
            let depth = bits.read(2) as usize;
            let mut list: [u8; 16] = std::array::from_fn(|i| i as u8);
            for i in 0..=depth {
                let size = 1 << i;
                let mut merged = [0u8; 16];
                for t in (0..16).step_by(size << 1) {
                    merge(bits, &mut merged[t..t + 2 * size], &list[t..t + 2 * size], size);
                }
                list = merged;
            }
            tree.symbols = list;
        }
        Ok(tree)
    }
}

/// Fusionne deux listes consécutives de `size` éléments, un bit choisissant à chaque pas.
fn merge(bits: &mut Bits, out: &mut [u8], input: &[u8], size: usize) {
    let (mut a, mut b) = (0, size);
    let (mut left_a, mut left_b) = (size, size);
    let mut o = 0;
    while left_a > 0 && left_b > 0 {
        if !bits.bit() {
            out[o] = input[a];
            a += 1;
            left_a -= 1;
        } else {
            out[o] = input[b];
            b += 1;
            left_b -= 1;
        }
        o += 1;
    }
    for _ in 0..left_a {
        out[o] = input[a];
        a += 1;
        o += 1;
    }
    for _ in 0..left_b {
        out[o] = input[b];
        b += 1;
        o += 1;
    }
}

/// Un paquet de valeurs d'une même nature.
struct Bundle {
    /// Bits du compteur qui annonce combien de valeurs suivent.
    len: u32,
    tree: Tree,
    data: Vec<i16>,
    /// Jusqu'où les valeurs sont décodées ; `None` quand le paquet est épuisé pour ce plan.
    decoded: Option<usize>,
    /// Prochaine valeur à consommer.
    read: usize,
}

impl Bundle {
    fn new(capacity: usize) -> Self {
        Self { len: 0, tree: Tree::default(), data: vec![0; capacity], decoded: Some(0), read: 0 }
    }

    /// Combien de nouvelles valeurs lire, ou `None` s'il en reste à consommer, ou plus rien.
    fn start(&mut self, bits: &mut Bits) -> Option<usize> {
        let decoded = self.decoded?;
        if decoded > self.read {
            return None;
        }
        let count = bits.read(self.len) as usize;
        if count == 0 {
            self.decoded = None;
            return None;
        }
        Some(count)
    }

    #[inline]
    fn next(&mut self) -> i32 {
        let v = self.data.get(self.read).copied().unwrap_or(0) as i32;
        self.read += 1;
        v
    }

    fn room(&self, from: usize, count: usize) -> Result<()> {
        match from + count <= self.data.len() {
            true => Ok(()),
            false => Err("paquet trop long".into()),
        }
    }
}

/// Un plan d'image, rangé en blocs entiers : sa largeur et sa hauteur sont arrondies à 16.
#[derive(Clone)]
pub struct Plane {
    pub data: Vec<u8>,
    pub stride: usize,
    /// Taille utile, en pixels.
    pub width: usize,
    pub height: usize,
}

impl Plane {
    fn new(width: usize, height: usize, fill: u8) -> Self {
        let stride = width.div_ceil(16) * 16;
        let rows = height.div_ceil(16) * 16;
        Self { data: vec![fill; stride * rows], stride, width, height }
    }
}

/// Une image décodée : luminance, puis bleu et rouge de chrominance (à demi résolution).
pub struct Frame {
    pub planes: [Plane; 3],
}

impl Frame {
    fn empty() -> Self {
        Self { planes: [Plane::new(0, 0, 0), Plane::new(0, 0, 0), Plane::new(0, 0, 0)] }
    }

    /// Convertit en RGBA 8 bits, dans les conventions de la vidéo : BT.601, plage réduite
    /// (16–235) jusqu'à la révision `i`, pleine à partir de `k`.
    pub fn to_rgba(&self, full_range: bool, out: &mut Vec<u8>) {
        let [y, cb, cr] = &self.planes;
        let (w, h) = (y.width, y.height);
        out.resize(w * h * 4, 255);
        let (scale, offset) = match full_range {
            true => (1.0f32, 0.0f32),
            false => (255.0 / 219.0, 16.0),
        };
        let chroma_scale = if full_range { 1.0 } else { 255.0 / 224.0 };
        for row in 0..h {
            let line = &mut out[row * w * 4..(row + 1) * w * 4];
            let yl = &y.data[row * y.stride..];
            let cbl = &cb.data[(row / 2) * cb.stride..];
            let crl = &cr.data[(row / 2) * cr.stride..];
            for col in 0..w {
                let luma = (yl[col] as f32 - offset) * scale;
                let u = (cbl[col / 2] as f32 - 128.0) * chroma_scale;
                let v = (crl[col / 2] as f32 - 128.0) * chroma_scale;
                let px = &mut line[col * 4..col * 4 + 4];
                px[0] = (luma + 1.402 * v).round().clamp(0.0, 255.0) as u8;
                px[1] = (luma - 0.344_136 * u - 0.714_136 * v).round().clamp(0.0, 255.0) as u8;
                px[2] = (luma + 1.772 * u).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Le décodeur : il garde l'image précédente, sur laquelle la suivante s'appuie.
pub struct VideoDecoder {
    revision: u8,
    alpha: bool,
    swap_planes: bool,
    width: usize,
    height: usize,
    current: Frame,
    last: Frame,
    bundles: Vec<Bundle>,
    col_high: [Tree; 16],
    col_last: i32,
}

impl VideoDecoder {
    pub fn new(header: &super::Header) -> Self {
        let (w, h) = (header.width as usize, header.height as usize);
        let blank = || Frame {
            planes: [
                Plane::new(w, h, 0),
                Plane::new(w.div_ceil(2), h.div_ceil(2), 128),
                Plane::new(w.div_ceil(2), h.div_ceil(2), 128),
            ],
        };
        let blocks = w.div_ceil(8) * h.div_ceil(8);
        Self {
            revision: header.revision,
            alpha: header.alpha,
            swap_planes: header.revision >= b'h',
            width: w,
            height: h,
            current: blank(),
            last: blank(),
            bundles: (0..SOURCES).map(|_| Bundle::new(blocks * 64)).collect(),
            col_high: [Tree::default(); 16],
            col_last: 0,
        }
    }

    /// La vidéo est-elle en pleine plage de couleurs ?
    pub fn full_range(&self) -> bool {
        self.revision == b'k'
    }

    /// Décode une image et rend le résultat. Les images s'enchaînent : il faut les décoder
    /// toutes, dans l'ordre, sans en sauter.
    pub fn decode(&mut self, packet: &[u8]) -> Result<&Frame> {
        let mut bits = Bits::new(packet);
        if self.alpha {
            // Le plan alpha précède les autres ; la cinématique n'en a pas, on le saute.
            if self.revision >= b'i' {
                bits.skip(32);
            }
            let mut scratch = Plane::new(self.width, self.height, 0);
            let previous = Plane::new(self.width, self.height, 0);
            self.decode_plane(&mut bits, &mut scratch, &previous, false)?;
        }
        if self.revision >= b'i' {
            bits.skip(32);
        }

        // Les deux images sont sorties de la structure le temps du décodage : la précédente est lue
        // pendant que la nouvelle s'écrit, et le décodeur doit rester empruntable pour ses paquets.
        let mut current = std::mem::replace(&mut self.current, Frame::empty());
        let last = std::mem::replace(&mut self.last, Frame::empty());
        let mut result = Ok(());
        for plane in 0..3 {
            let index = match plane == 0 || !self.swap_planes {
                true => plane,
                false => plane ^ 3,
            };
            result = self.decode_plane(&mut bits, &mut current.planes[index], &last.planes[index], plane != 0);
            if result.is_err() || bits.left() <= 0 {
                break;
            }
        }
        // La nouvelle image devient la référence de la suivante, même incomplète : une image
        // abîmée se répare à la prochaine image clé, alors qu'un décodeur vide ne se répare pas.
        self.current = last;
        self.last = current;
        result?;
        Ok(&self.last)
    }

    fn init_lengths(&mut self, width: usize, bw: usize) {
        let width = width.div_ceil(8) * 8;
        let log2 = |x: usize| (usize::BITS - 1 - x.leading_zeros()) + 1;
        self.bundles[SRC_BLOCK_TYPES].len = log2((width >> 3) + 511);
        self.bundles[SRC_SUB_BLOCK_TYPES].len = log2((width >> 4) + 511);
        self.bundles[SRC_COLORS].len = log2(bw * 64 + 511);
        for s in [SRC_INTRA_DC, SRC_INTER_DC, SRC_X_OFF, SRC_Y_OFF] {
            self.bundles[s].len = log2((width >> 3) + 511);
        }
        self.bundles[SRC_PATTERN].len = log2((bw << 3) + 511);
        self.bundles[SRC_RUN].len = log2(bw * 48 + 511);
    }

    fn read_bundle(&mut self, bits: &mut Bits, source: usize) -> Result<()> {
        if source == SRC_COLORS {
            for i in 0..16 {
                self.col_high[i] = Tree::parse(bits)?;
            }
            self.col_last = 0;
        }
        if source != SRC_INTRA_DC && source != SRC_INTER_DC {
            self.bundles[source].tree = Tree::parse(bits)?;
        }
        let b = &mut self.bundles[source];
        b.decoded = Some(0);
        b.read = 0;
        Ok(())
    }

    fn read_block_types(&mut self, bits: &mut Bits, source: usize) -> Result<()> {
        let revision = self.revision;
        let b = &mut self.bundles[source];
        let Some(mut count) = b.start(bits) else { return Ok(()) };
        if revision == b'k' {
            count ^= 0xBB;
            if count == 0 {
                b.decoded = None;
                return Ok(());
            }
        }
        let from = b.decoded.unwrap_or(0);
        b.room(from, count)?;
        let end = from + count;
        if bits.bit() {
            let v = bits.read(4) as i16;
            b.data[from..end].fill(v);
        } else {
            let tree = b.tree;
            let mut at = from;
            let mut last = 0i16;
            while at < end {
                let v = tree.read(bits);
                if v < 12 {
                    last = v as i16;
                    b.data[at] = last;
                    at += 1;
                } else {
                    let run = RLE_LENGTHS[(v - 12) as usize];
                    if end - at < run {
                        return Err("plage de types trop longue".into());
                    }
                    b.data[at..at + run].fill(last);
                    at += run;
                }
            }
        }
        b.decoded = Some(end);
        Ok(())
    }

    fn read_colors(&mut self, bits: &mut Bits) -> Result<()> {
        let old = self.revision < b'i';
        let b = &mut self.bundles[SRC_COLORS];
        let Some(count) = b.start(bits) else { return Ok(()) };
        let from = b.decoded.unwrap_or(0);
        b.room(from, count)?;
        let end = from + count;
        let color = |bits: &mut Bits, col_last: &mut i32, high: &[Tree; 16], tree: &Tree| {
            *col_last = high[*col_last as usize].read(bits);
            let mut v = (*col_last << 4) | tree.read(bits);
            if old {
                let sign = ((v as u8 as i8) as i32) >> 7;
                v = ((v & 0x7F) ^ sign) - sign;
                v += 0x80;
            }
            v as u8 as i16
        };
        let tree = b.tree;
        if bits.bit() {
            let v = color(bits, &mut self.col_last, &self.col_high, &tree);
            b.data[from..end].fill(v);
        } else {
            for at in from..end {
                if bits.left() < 2 {
                    return Err("couleurs tronquées".into());
                }
                let v = color(bits, &mut self.col_last, &self.col_high, &tree);
                b.data[at] = v;
            }
        }
        b.decoded = Some(end);
        Ok(())
    }

    fn read_patterns(&mut self, bits: &mut Bits) -> Result<()> {
        let b = &mut self.bundles[SRC_PATTERN];
        let Some(count) = b.start(bits) else { return Ok(()) };
        let from = b.decoded.unwrap_or(0);
        b.room(from, count)?;
        for at in from..from + count {
            if bits.left() < 2 {
                return Err("motifs tronqués".into());
            }
            let tree = b.tree;
            let low = tree.read(bits);
            let high = tree.read(bits);
            b.data[at] = (low | (high << 4)) as i16;
        }
        b.decoded = Some(from + count);
        Ok(())
    }

    fn read_motion(&mut self, bits: &mut Bits, source: usize) -> Result<()> {
        let b = &mut self.bundles[source];
        let Some(count) = b.start(bits) else { return Ok(()) };
        let from = b.decoded.unwrap_or(0);
        b.room(from, count)?;
        let signed = |bits: &mut Bits, v: i32| match v != 0 && bits.bit() {
            true => -v,
            false => v,
        };
        if bits.bit() {
            let v = bits.read(4) as i32;
            let v = signed(bits, v);
            b.data[from..from + count].fill(v as i16);
        } else {
            let tree = b.tree;
            for at in from..from + count {
                let v = tree.read(bits);
                let v = signed(bits, v) as i16;
                b.data[at] = v;
            }
        }
        b.decoded = Some(from + count);
        Ok(())
    }

    fn read_runs(&mut self, bits: &mut Bits) -> Result<()> {
        let b = &mut self.bundles[SRC_RUN];
        let Some(count) = b.start(bits) else { return Ok(()) };
        let from = b.decoded.unwrap_or(0);
        b.room(from, count)?;
        if bits.bit() {
            let v = bits.read(4) as i16;
            b.data[from..from + count].fill(v);
        } else {
            let tree = b.tree;
            for at in from..from + count {
                let v = tree.read(bits) as i16;
                b.data[at] = v;
            }
        }
        b.decoded = Some(from + count);
        Ok(())
    }

    fn read_dcs(&mut self, bits: &mut Bits, source: usize, signed: bool) -> Result<()> {
        let b = &mut self.bundles[source];
        let Some(count) = b.start(bits) else { return Ok(()) };
        let from = b.decoded.unwrap_or(0);
        b.room(from, count)?;
        let read_signed = |bits: &mut Bits, v: i32| match v != 0 && bits.bit() {
            true => -v,
            false => v,
        };
        let mut v = bits.read(DC_START_BITS - signed as u32) as i32;
        if signed {
            v = read_signed(bits, v);
        }
        let mut at = from;
        b.data[at] = v as i16;
        at += 1;
        let rest = count - 1;
        let mut i = 0;
        while i < rest {
            let group = (rest - i).min(8);
            let size = bits.read(4);
            for _ in 0..group {
                if size != 0 {
                    let d = bits.read(size) as i32;
                    v += read_signed(bits, d);
                    if !(-32768..=32767).contains(&v) {
                        return Err(format!("coefficient continu hors bornes : {v}"));
                    }
                }
                b.data[at] = v as i16;
                at += 1;
            }
            i += 8;
        }
        b.decoded = Some(at);
        Ok(())
    }

    fn decode_plane(&mut self, bits: &mut Bits, plane: &mut Plane, prev: &Plane, chroma: bool) -> Result<()> {
        let bw = if chroma { self.width.div_ceil(16) } else { self.width.div_ceil(8) };
        let bh = if chroma { self.height.div_ceil(16) } else { self.height.div_ceil(8) };
        let width = self.width >> chroma as u32;
        let height = self.height >> chroma as u32;
        let stride = plane.stride;

        if self.revision == b'k' && bits.bit() {
            let fill = bits.read(8) as u8;
            for row in 0..height {
                plane.data[row * stride..row * stride + width].fill(fill);
            }
            bits.align32();
            return Ok(());
        }

        self.init_lengths(width.max(8), bw);
        for source in 0..SOURCES {
            self.read_bundle(bits, source)?;
        }

        // Dernier coin d'où un bloc peut être copié : le bas droit du plan.
        let ref_end = ((bw - 1) + stride * (bh - 1)) * 8;

        let mut block: [i16; 64];
        let mut ublock = [0u8; 64];
        let mut coeffs: [i32; 64];
        let mut coef_idx = [0usize; 64];

        for by in 0..bh {
            self.read_block_types(bits, SRC_BLOCK_TYPES)?;
            self.read_block_types(bits, SRC_SUB_BLOCK_TYPES)?;
            self.read_colors(bits)?;
            self.read_patterns(bits)?;
            self.read_motion(bits, SRC_X_OFF)?;
            self.read_motion(bits, SRC_Y_OFF)?;
            self.read_dcs(bits, SRC_INTRA_DC, false)?;
            self.read_dcs(bits, SRC_INTER_DC, true)?;
            self.read_runs(bits)?;

            let mut bx = 0;
            while bx < bw {
                let dst = 8 * by * stride + bx * 8;
                let kind = self.bundles[SRC_BLOCK_TYPES].next();
                // Un bloc 16x16 occupe quatre cases ; les trois autres répètent son type.
                if ((by & 1) != 0 || (bx & 1) != 0) && kind == SCALED {
                    bx += 2;
                    continue;
                }
                match kind {
                    SKIP => copy_block(&mut plane.data, dst, &prev.data, dst, stride),
                    SCALED => {
                        let sub = self.bundles[SRC_SUB_BLOCK_TYPES].next();
                        match sub {
                            RUN => self.run_block(bits, &mut ublock, 8, 0)?,
                            INTRA => {
                                coeffs = [0; 64];
                                coeffs[0] = self.bundles[SRC_INTRA_DC].next();
                                let (q, count) = read_dct_coeffs(bits, &mut coeffs, &mut coef_idx, None)?;
                                unquantize(&mut coeffs, &INTRA_QUANT[q], count, &coef_idx);
                                idct_put(&mut ublock, 0, 8, &mut coeffs);
                            }
                            FILL => {
                                let v = self.bundles[SRC_COLORS].next() as u8;
                                for row in 0..16 {
                                    plane.data[dst + row * stride..dst + row * stride + 16].fill(v);
                                }
                            }
                            PATTERN => self.pattern_block(&mut ublock, 0, 8),
                            RAW => {
                                for px in ublock.iter_mut() {
                                    *px = self.bundles[SRC_COLORS].next() as u8;
                                }
                            }
                            other => return Err(format!("type de bloc 16x16 inconnu : {other}")),
                        }
                        if sub != FILL {
                            // Chaque pixel du bloc 8x8 devient un carré de 2x2.
                            for j in 0..8 {
                                for i in 0..8 {
                                    let v = ublock[j * 8 + i];
                                    let at = dst + 2 * j * stride + 2 * i;
                                    plane.data[at] = v;
                                    plane.data[at + 1] = v;
                                    plane.data[at + stride] = v;
                                    plane.data[at + stride + 1] = v;
                                }
                            }
                        }
                        bx += 1;
                    }
                    MOTION => self.motion(&mut plane.data, dst, prev, stride, ref_end)?,
                    RUN => self.run_block(bits, &mut plane.data, stride, dst)?,
                    RESIDUE => {
                        self.motion(&mut plane.data, dst, prev, stride, ref_end)?;
                        block = [0; 64];
                        let masks = bits.read(7) as i32;
                        read_residue(bits, &mut block, masks);
                        for j in 0..8 {
                            for i in 0..8 {
                                let at = dst + j * stride + i;
                                plane.data[at] = (plane.data[at] as i32 + block[j * 8 + i] as i32) as u8;
                            }
                        }
                    }
                    INTRA => {
                        coeffs = [0; 64];
                        coeffs[0] = self.bundles[SRC_INTRA_DC].next();
                        let (q, count) = read_dct_coeffs(bits, &mut coeffs, &mut coef_idx, None)?;
                        unquantize(&mut coeffs, &INTRA_QUANT[q], count, &coef_idx);
                        idct_put(&mut plane.data, dst, stride, &mut coeffs);
                    }
                    FILL => {
                        let v = self.bundles[SRC_COLORS].next() as u8;
                        for row in 0..8 {
                            plane.data[dst + row * stride..dst + row * stride + 8].fill(v);
                        }
                    }
                    INTER => {
                        self.motion(&mut plane.data, dst, prev, stride, ref_end)?;
                        coeffs = [0; 64];
                        coeffs[0] = self.bundles[SRC_INTER_DC].next();
                        let (q, count) = read_dct_coeffs(bits, &mut coeffs, &mut coef_idx, None)?;
                        unquantize(&mut coeffs, &INTER_QUANT[q], count, &coef_idx);
                        idct_add(&mut plane.data, dst, stride, &mut coeffs);
                    }
                    PATTERN => self.pattern_block(&mut plane.data, dst, stride),
                    RAW => {
                        for j in 0..8 {
                            for i in 0..8 {
                                plane.data[dst + j * stride + i] = self.bundles[SRC_COLORS].next() as u8;
                            }
                        }
                    }
                    other => return Err(format!("type de bloc inconnu : {other}")),
                }
                bx += 1;
            }
        }

        // Le plan suivant commence sur un mot de 32 bits.
        bits.align32();
        Ok(())
    }

    fn motion(&mut self, data: &mut [u8], dst: usize, prev: &Plane, stride: usize, ref_end: usize) -> Result<()> {
        let x = self.bundles[SRC_X_OFF].next() as isize;
        let y = self.bundles[SRC_Y_OFF].next() as isize;
        let from = dst as isize + x + y * stride as isize;
        if from < 0 || from as usize > ref_end {
            return Err(format!("copie hors de l'image ({x}, {y})"));
        }
        copy_block(data, dst, &prev.data, from as usize, stride);
        Ok(())
    }

    /// Un bloc rempli par plages, dans l'un des seize ordres de parcours.
    fn run_block(&mut self, bits: &mut Bits, out: &mut [u8], stride: usize, dst: usize) -> Result<()> {
        if bits.left() < 4 {
            return Err("bloc par plages tronqué".into());
        }
        let scan = &PATTERNS[bits.read(4) as usize];
        let at = |k: u8| dst + (k as usize & 7) + (k as usize >> 3) * stride;
        let mut i = 0usize;
        let mut s = 0usize;
        loop {
            let run = self.bundles[SRC_RUN].next() as usize + 1;
            i += run;
            if i > 64 {
                return Err("plage hors du bloc".into());
            }
            if bits.bit() {
                let v = self.bundles[SRC_COLORS].next() as u8;
                for _ in 0..run {
                    out[at(scan[s])] = v;
                    s += 1;
                }
            } else {
                for _ in 0..run {
                    out[at(scan[s])] = self.bundles[SRC_COLORS].next() as u8;
                    s += 1;
                }
            }
            if i >= 63 {
                break;
            }
        }
        if i == 63 {
            out[at(scan[s])] = self.bundles[SRC_COLORS].next() as u8;
        }
        Ok(())
    }

    /// Deux couleurs, et un octet par ligne qui dit laquelle va où.
    fn pattern_block(&mut self, out: &mut [u8], dst: usize, stride: usize) {
        let colors = [self.bundles[SRC_COLORS].next() as u8, self.bundles[SRC_COLORS].next() as u8];
        for j in 0..8 {
            let mut v = self.bundles[SRC_PATTERN].next();
            for i in 0..8 {
                out[dst + j * stride + i] = colors[(v & 1) as usize];
                v >>= 1;
            }
        }
    }
}

fn copy_block(dst: &mut [u8], at: usize, src: &[u8], from: usize, stride: usize) {
    for row in 0..8 {
        let d = at + row * stride;
        let s = from + row * stride;
        dst[d..d + 8].copy_from_slice(&src[s..s + 8]);
    }
}

/// Lit les coefficients alternatifs d'un bloc DCT, par plans de bits décroissants : d'abord les
/// gros coefficients, puis de plus en plus fins. Rend la quantification et le nombre de
/// coefficients lus.
fn read_dct_coeffs(
    bits: &mut Bits,
    block: &mut [i32; 64],
    coef_idx: &mut [usize; 64],
    q: Option<usize>,
) -> Result<(usize, usize)> {
    let mut coef_list = [0i32; 128];
    let mut mode_list = [0i32; 128];
    let mut list_start = 64usize;
    let mut list_end = 64usize;
    let mut count = 0usize;

    if bits.left() < 4 {
        return Err("bloc DCT tronqué".into());
    }
    for (c, m) in [(4, 0), (24, 0), (44, 0), (1, 3), (2, 3), (3, 3)] {
        coef_list[list_end] = c;
        mode_list[list_end] = m;
        list_end += 1;
    }

    let value = |bits: &mut Bits, n: i32| -> i32 {
        if n == 0 {
            1 - ((bits.read(1) as i32) << 1)
        } else {
            let t = bits.read(n as u32) as i32 | (1 << n);
            match bits.bit() {
                true => -t,
                false => t,
            }
        }
    };

    let mut n = bits.read(4) as i32 - 1;
    while n >= 0 {
        let mut pos = list_start;
        while pos < list_end {
            if (mode_list[pos] | coef_list[pos]) == 0 || !bits.bit() {
                pos += 1;
                continue;
            }
            let mut ccoef = coef_list[pos];
            let mode = mode_list[pos];
            match mode {
                0 | 2 => {
                    if mode == 0 {
                        coef_list[pos] = ccoef + 4;
                        mode_list[pos] = 1;
                    } else {
                        coef_list[pos] = 0;
                        mode_list[pos] = 0;
                        pos += 1;
                    }
                    for _ in 0..4 {
                        if bits.bit() {
                            list_start -= 1;
                            coef_list[list_start] = ccoef;
                            mode_list[list_start] = 3;
                        } else {
                            let t = value(bits, n);
                            block[SCAN[ccoef as usize] as usize] = t;
                            coef_idx[count] = ccoef as usize;
                            count += 1;
                        }
                        ccoef += 1;
                    }
                }
                1 => {
                    mode_list[pos] = 2;
                    for _ in 0..3 {
                        ccoef += 4;
                        coef_list[list_end] = ccoef;
                        mode_list[list_end] = 2;
                        list_end += 1;
                    }
                }
                _ => {
                    let t = value(bits, n);
                    block[SCAN[ccoef as usize] as usize] = t;
                    coef_idx[count] = ccoef as usize;
                    count += 1;
                    coef_list[pos] = 0;
                    mode_list[pos] = 0;
                    pos += 1;
                }
            }
        }
        n -= 1;
    }

    let quant = match q {
        Some(q) => q,
        None => bits.read(4) as usize,
    };
    Ok((quant, count))
}

fn unquantize(block: &mut [i32; 64], quant: &[i32; 64], count: usize, coef_idx: &[usize; 64]) {
    block[0] = block[0].wrapping_mul(quant[0]) >> 11;
    for &idx in &coef_idx[..count] {
        let at = SCAN[idx] as usize;
        block[at] = block[at].wrapping_mul(quant[idx]) >> 11;
    }
}

/// Lit la correction d'un bloc copié : des coefficients en valeur directe, par plans de bits.
fn read_residue(bits: &mut Bits, block: &mut [i16; 64], mut masks: i32) {
    let mut coef_list = [0i32; 128];
    let mut mode_list = [0i32; 128];
    let mut list_start = 64usize;
    let mut list_end = 64usize;
    let mut nonzero = [0usize; 64];
    let mut nonzero_count = 0usize;

    for (c, m) in [(4, 0), (24, 0), (44, 0), (0, 2)] {
        coef_list[list_end] = c;
        mode_list[list_end] = m;
        list_end += 1;
    }

    let mut mask = 1i32 << bits.read(3);
    while mask != 0 {
        for &at in &nonzero[..nonzero_count] {
            if !bits.bit() {
                continue;
            }
            if block[at] < 0 {
                block[at] -= mask as i16;
            } else {
                block[at] += mask as i16;
            }
            masks -= 1;
            if masks < 0 {
                return;
            }
        }
        let mut pos = list_start;
        while pos < list_end {
            if (coef_list[pos] | mode_list[pos]) == 0 || !bits.bit() {
                pos += 1;
                continue;
            }
            let mut ccoef = coef_list[pos];
            let mode = mode_list[pos];
            match mode {
                0 | 2 => {
                    if mode == 0 {
                        coef_list[pos] = ccoef + 4;
                        mode_list[pos] = 1;
                    } else {
                        coef_list[pos] = 0;
                        mode_list[pos] = 0;
                        pos += 1;
                    }
                    for _ in 0..4 {
                        if bits.bit() {
                            list_start -= 1;
                            coef_list[list_start] = ccoef;
                            mode_list[list_start] = 3;
                        } else {
                            let at = SCAN[ccoef as usize] as usize;
                            nonzero[nonzero_count] = at;
                            nonzero_count += 1;
                            block[at] = if bits.bit() { -mask } else { mask } as i16;
                            masks -= 1;
                            if masks < 0 {
                                return;
                            }
                        }
                        ccoef += 1;
                    }
                }
                1 => {
                    mode_list[pos] = 2;
                    for _ in 0..3 {
                        ccoef += 4;
                        coef_list[list_end] = ccoef;
                        mode_list[list_end] = 2;
                        list_end += 1;
                    }
                }
                _ => {
                    let at = SCAN[ccoef as usize] as usize;
                    nonzero[nonzero_count] = at;
                    nonzero_count += 1;
                    block[at] = if bits.bit() { -mask } else { mask } as i16;
                    coef_list[pos] = 0;
                    mode_list[pos] = 0;
                    pos += 1;
                    masks -= 1;
                    if masks < 0 {
                        return;
                    }
                }
            }
        }
        mask >>= 1;
    }
}

// --- DCT inverse, en virgule fixe, telle que l'encodeur l'a supposée -------------------------

const A1: i32 = 2896; // (1/√2) << 12
const A2: i32 = 2217;
const A3: i32 = 3784;
const A4: i32 = -5352;

#[inline]
fn mul(x: i32, y: i32) -> i32 {
    x.wrapping_mul(y) >> 11
}

/// Une transformée à huit points, sur `src[s*step]`, rangée dans `out` dans le même ordre.
#[inline]
fn transform(s: [i32; 8]) -> [i32; 8] {
    let a0 = s[0].wrapping_add(s[4]);
    let a1 = s[0].wrapping_sub(s[4]);
    let a2 = s[2].wrapping_add(s[6]);
    let a3 = mul(A1, s[2].wrapping_sub(s[6]));
    let a4 = s[5].wrapping_add(s[3]);
    let a5 = s[5].wrapping_sub(s[3]);
    let a6 = s[1].wrapping_add(s[7]);
    let a7 = s[1].wrapping_sub(s[7]);
    let b0 = a4.wrapping_add(a6);
    let b1 = mul(A3, a5.wrapping_add(a7));
    let b2 = mul(A4, a5).wrapping_sub(b0).wrapping_add(b1);
    let b3 = mul(A1, a6.wrapping_sub(a4)).wrapping_sub(b2);
    let b4 = mul(A2, a7).wrapping_add(b3).wrapping_sub(b1);
    [
        a0.wrapping_add(a2).wrapping_add(b0),
        a1.wrapping_add(a3).wrapping_sub(a2).wrapping_add(b2),
        a1.wrapping_sub(a3).wrapping_add(a2).wrapping_add(b3),
        a0.wrapping_sub(a2).wrapping_sub(b4),
        a0.wrapping_sub(a2).wrapping_add(b4),
        a1.wrapping_sub(a3).wrapping_add(a2).wrapping_sub(b3),
        a1.wrapping_add(a3).wrapping_sub(a2).wrapping_sub(b2),
        a0.wrapping_add(a2).wrapping_sub(b0),
    ]
}

/// Les colonnes d'abord ; une colonne sans coefficient alternatif se recopie telle quelle.
fn idct_columns(block: &[i32; 64]) -> [i32; 64] {
    let mut temp = [0i32; 64];
    for i in 0..8 {
        let col: [i32; 8] = std::array::from_fn(|k| block[i + 8 * k]);
        let out = if col[1..].iter().all(|&v| v == 0) { [col[0]; 8] } else { transform(col) };
        for k in 0..8 {
            temp[i + 8 * k] = out[k];
        }
    }
    temp
}

#[inline]
fn round_row(v: i32) -> i32 {
    v.wrapping_add(0x7F) >> 8
}

fn idct_put(out: &mut [u8], dst: usize, stride: usize, block: &mut [i32; 64]) {
    let temp = idct_columns(block);
    for row in 0..8 {
        let line: [i32; 8] = std::array::from_fn(|k| temp[row * 8 + k]);
        let res = transform(line);
        for k in 0..8 {
            out[dst + row * stride + k] = round_row(res[k]) as u8;
        }
    }
}

fn idct_add(out: &mut [u8], dst: usize, stride: usize, block: &mut [i32; 64]) {
    let temp = idct_columns(block);
    for row in 0..8 {
        let line: [i32; 8] = std::array::from_fn(|k| temp[row * 8 + k]);
        let res = transform(line);
        for k in 0..8 {
            let at = dst + row * stride + k;
            out[at] = (out[at] as i32).wrapping_add(round_row(res[k])) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chaque arbre est complet : tout motif de bits désigne une feuille, et toutes les feuilles
    /// sont atteignables. Une seule table mal recopiée et ce ne serait plus vrai.
    #[test]
    fn every_huffman_tree_is_complete() {
        for (t, vlc) in vlcs().iter().enumerate() {
            let kraft: f64 = TREE_LENS[t].iter().map(|&l| 0.5f64.powi(l as i32)).sum();
            assert!((kraft - 1.0).abs() < 1e-9, "arbre {t} : somme de Kraft {kraft}");
            let mut seen = [false; 16];
            for &(leaf, len) in &vlc.table {
                assert!(len > 0, "arbre {t} : case vide");
                seen[leaf as usize] = true;
            }
            assert!(seen.iter().all(|&s| s), "arbre {t} : feuille inatteignable");
        }
    }

    /// Un bloc qui n'a que sa composante continue se décode en aplat.
    #[test]
    fn a_dc_only_block_is_flat() {
        let mut block = [0i32; 64];
        block[0] = 100 << 8;
        let mut out = vec![0u8; 64];
        idct_put(&mut out, 0, 8, &mut block);
        assert!(out.iter().all(|&v| v == out[0]), "{out:?}");
    }

    /// Le parcours des coefficients visite chaque case une fois.
    #[test]
    fn the_scan_order_is_a_permutation() {
        let mut seen = [false; 64];
        for &s in &SCAN {
            assert!(!seen[s as usize]);
            seen[s as usize] = true;
        }
        for pattern in &PATTERNS {
            let mut seen = [false; 64];
            for &s in pattern {
                seen[s as usize] = true;
            }
            assert!(seen.iter().all(|&s| s));
        }
    }
}
