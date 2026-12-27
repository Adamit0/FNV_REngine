//! Couverture du test alpha (Ignacio Castaño, « Computing Alpha Mipmaps »).
//! Le shader garde a >= seuil. Un histogramme donne en 256 pas le seuil local
//! le plus proche de la couverture du niveau zéro, sans retester toute l'image.
//! DXT3 et DXT5 séparent l'alpha des couleurs, seuls les huit octets de tête
//! changent. Le DXT1 troué demande de reconstruire les surfaces sous-pixel.
use crate::formats::dds::{DdsFormat, DdsImage};

fn palette(a: u8, b: u8) -> [u8; 8] {
    // BC3, Direct3D Block Compression. Dans le second mode, 6 et 7
    // désignent les deux extrêmes, indépendamment des deux bornes.
    let mut p = [a, b, 0, 0, 0, 0, 0, 255];
    let steps = if a > b { 7 } else { 5 };
    for i in 1..steps {
        p[i + 1] = (((steps - i) * a as usize + i * b as usize + steps / 2) / steps) as u8;
    }
    p
}

pub(super) fn block_alpha(format: DdsFormat, b: &[u8]) -> [u8; 16] {
    let bits = u64::from_le_bytes(b[..8].try_into().unwrap());
    match format {
        DdsFormat::Bc1 => {
            if bits as u16 > (bits >> 16) as u16 {
                return [255; 16];
            }
            std::array::from_fn(|i| {
                if (bits >> (32 + 2 * i)) & 3 == 3 {
                    0
                } else {
                    255
                }
            })
        }
        DdsFormat::Bc2 => std::array::from_fn(|i| ((bits >> (4 * i)) & 15) as u8 * 17),
        DdsFormat::Bc3 => {
            let p = palette(b[0], b[1]);
            std::array::from_fn(|i| p[((bits >> (16 + 3 * i)) & 7) as usize])
        }
        _ => unreachable!(),
    }
}

pub(super) fn plane(format: DdsFormat, w: usize, h: usize, bytes: &[u8]) -> Vec<u8> {
    if format == DdsFormat::Rgba8 {
        return bytes.chunks_exact(4).map(|p| p[3]).collect();
    }
    let mut pixels = vec![0; w * h];
    let stride = if format == DdsFormat::Bc1 { 8 } else { 16 };
    let across = w.div_ceil(4);
    for (i, b) in bytes.chunks_exact(stride).enumerate() {
        let x = i % across * 4;
        let y = i / across * 4;
        let a = block_alpha(format, b);
        let len = (w - x).min(4);
        for row in 0..(h - y).min(4) {
            let start = (y + row) * w + x;
            pixels[start..start + len].copy_from_slice(&a[row * 4..row * 4 + len]);
        }
    }
    pixels
}

// En DXT1, seul l'indice 3 du mode à trois couleurs est transparent.
// Un bit par trou, dans le bit de poids faible de chaque paire.
fn holes(b: &[u8]) -> u32 {
    let code = u64::from_le_bytes(b.try_into().unwrap());
    if code as u16 > (code >> 16) as u16 {
        return 0;
    }
    let indices = (code >> 32) as u32;
    indices & (indices >> 1) & 0x5555_5555
}

// Pour des blocs entiers, compter les pixels visibles et produire directement
// les quatre moyennes 2 × 2. Même arrondi que reduce, sans déplier le niveau zéro.
fn half_mask(w: usize, h: usize, bytes: &[u8]) -> (Vec<u8>, usize) {
    let mut visible = w * h;
    let mut pixels = vec![255; visible / 4];
    for (row, out) in bytes.chunks_exact(2 * w).zip(pixels.chunks_exact_mut(w)) {
        let (top, bottom) = out.split_at_mut(w / 2);
        for (i, b) in row.chunks_exact(8).enumerate() {
            let mask = holes(b);
            if mask == 0 {
                continue;
            }
            visible -= mask.count_ones() as usize;
            let mean = |part: u32| (((4 - (part & 0x0505).count_ones()) * 255 + 2) / 4) as u8;
            top[2 * i] = mean(mask);
            top[2 * i + 1] = mean(mask >> 4);
            bottom[2 * i] = mean(mask >> 16);
            bottom[2 * i + 1] = mean(mask >> 20);
        }
    }
    (pixels, visible)
}

// Blocs entiers de DXT3 ou DXT5. Le seuil et la couverture initiale se
// déduisent du même histogramme, sans déployer un plan d'alpha intermédiaire.
fn frequencies(f: DdsFormat, bytes: &[u8]) -> [usize; 256] {
    let mut hist = [0; 256];
    for b in bytes.chunks_exact(16) {
        if f == DdsFormat::Bc3 && b[2..8] == [0; 6] {
            hist[b[0] as usize] += 16;
        } else {
            for a in block_alpha(f, b) {
                hist[a as usize] += 1;
            }
        }
    }
    hist
}

// Un seuil 256 désigne une couverture nulle. À erreur égale on choisit
// la correction la plus faible, pour ne pas modifier un mip déjà juste.
fn cutoff(hist: &[usize; 256], threshold: u8, goal: usize) -> (usize, usize) {
    let mut kept = 0usize;
    let mut best = (usize::MAX, usize::MAX, 0);
    for t in (1..=256usize).rev() {
        if t < 256 {
            kept += hist[t];
        }
        best = best.min((kept.abs_diff(goal), t.abs_diff(threshold as usize), t));
    }
    (best.2, best.0)
}

// Une couleur DXT1 est soit transparente, soit opaque. Retrouver la fraction
// occupée à partir du masque fin, avant qu'elle ne soit arrondie à un bit.
fn reduce(src: &[u8], width: usize, w: usize, h: usize) -> Vec<u8> {
    let height = src.len() / width;
    let mut dst = Vec::with_capacity(w * h);
    // Quand chaque texel reçoit exactement quatre voisins, les prendre par rangées
    // sans recalculer leurs limites. Les dimensions impaires suivent la règle générale.
    if width == 2 * w && height == 2 * h {
        for rows in src.chunks_exact(2 * width) {
            let (a, b) = rows.split_at(width);
            dst.extend(a.chunks_exact(2).zip(b.chunks_exact(2)).map(|(p, q)| {
                let sum = u16::from(p[0]) + u16::from(p[1]) + u16::from(q[0]) + u16::from(q[1]);
                ((sum + 2) / 4) as u8
            }));
        }
        return dst;
    }
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0u32;
            let mut count = 0;
            for sy in y * height / h..(y + 1) * height / h {
                for sx in x * width / w..(x + 1) * width / w {
                    sum += src[sy * width + sx] as u32;
                    count += 1;
                }
            }
            dst.push(((sum + count / 2) / count) as u8);
        }
    }
    dst
}

fn encode_bc1(block: &mut [u8], visible: [bool; 16]) {
    let old = u32::from_le_bytes(block[4..8].try_into().unwrap());
    let four = u16::from_le_bytes([block[0], block[1]]) > u16::from_le_bytes([block[2], block[3]]);
    if four {
        if visible.iter().all(|v| *v) {
            return;
        }
        // Il faut libérer l'indice 3. Échanger les couleurs RGB565 et
        // ramener les deux intermédiaires à la moyenne du mode à trois couleurs.
        block[..4].rotate_left(2);
    }
    let mut indices = 0u32;
    for (i, show) in visible.into_iter().enumerate() {
        let code = (old >> (2 * i)) & 3;
        let new = if !show {
            3
        } else if four && code < 2 {
            1 - code
        } else {
            code.min(2)
        };
        indices |= new << (2 * i);
    }
    block[4..8].copy_from_slice(&indices.to_le_bytes());
}

fn encode_bc3(block: &mut [u8], alpha: [u8; 16], threshold: u8) {
    let lo = *alpha.iter().min().unwrap();
    let hi = *alpha.iter().max().unwrap();
    // Un bloc uni choisit partout le premier indice, même si les deux bornes coïncident.
    if hi == lo {
        block[..8].copy_from_slice(&[hi, lo, 0, 0, 0, 0, 0, 0]);
        return;
    }
    let p = palette(hi, lo);
    // Chaque indice doit rester du bon côté du seuil après quantification.
    // Les deux extrémités garantissent qu'il y a toujours un candidat.
    let mut bits = hi as u64 | (lo as u64) << 8;
    for (i, v) in alpha.into_iter().enumerate() {
        // La palette commence par hi puis lo. Une borne est déjà un accord exact.
        let code = if v == hi {
            0
        } else if v == lo {
            1
        } else {
            p.iter()
                .enumerate()
                .min_by_key(|&(_, &a)| ((a >= threshold) != (v >= threshold), a.abs_diff(v)))
                .unwrap()
                .0 as u64
        };
        bits |= code << (16 + 3 * i);
    }
    block[..8].copy_from_slice(&bits.to_le_bytes());
}

pub(super) fn correct(image: &mut DdsImage, threshold: u8) -> usize {
    let f = image.format;
    if threshold == 0
        || !image.has_alpha
        || image.is_cube()
        || image.mip_count() < 2
        || matches!(f, DdsFormat::Bc4 | DdsFormat::Bc5)
    {
        return 0;
    }
    let (w, h, bytes) = image.mip(0).unwrap();
    let mut width = w as usize;
    let total = u64::from(w) * u64::from(h);
    let count = |alpha: &[u8]| alpha.iter().filter(|&&a| a >= threshold).count();
    // Le DXT1 doit garder sa silhouette. Pour les blocs DXT3 et DXT5 complets,
    // compter directement, sans recopier le grand niveau en mémoire.
    let mut base = Vec::new();
    let full = w.is_multiple_of(4) && h.is_multiple_of(4);
    let half = f == DdsFormat::Bc1 && full;
    let kept = if half {
        let (reduced, visible) = half_mask(width, h as usize, bytes);
        base = reduced;
        width /= 2;
        visible
    } else if full && matches!(f, DdsFormat::Bc2 | DdsFormat::Bc3) {
        bytes
            .chunks_exact(16)
            .map(|b| {
                if f == DdsFormat::Bc3 && b[2..8] == [0; 6] {
                    // Les seize indices désignent la première borne.
                    16 * usize::from(b[0] >= threshold)
                } else {
                    count(&block_alpha(f, b))
                }
            })
            .sum()
    } else {
        base = plane(f, width, h as usize, bytes);
        count(&base)
    };
    let kept = kept as u64;
    if kept == 0 || kept == total {
        return 0;
    }
    let mut changed = 0;
    for level in 1..image.mip_count() as usize {
        let (w, h, bytes) = image.mip(level).unwrap();
        let (w, h) = (w as usize, h as usize);
        let goal = ((kept * (w * h) as u64 + total / 2) / total) as usize;
        let full = w.is_multiple_of(4) && h.is_multiple_of(4);
        let (old, hist) = if full && matches!(f, DdsFormat::Bc2 | DdsFormat::Bc3) {
            let hist = frequencies(f, bytes);
            (hist[threshold as usize..].iter().sum::<usize>(), hist)
        } else {
            let (old, source) = if f == DdsFormat::Bc1 {
                let covered = if full {
                    w * h - bytes.chunks_exact(8).map(|b| holes(b).count_ones() as usize).sum::<usize>()
                } else {
                    count(&plane(f, w, h, bytes))
                };
                if level != 1 || !half {
                    base = reduce(&base, width, w, h);
                    width = w;
                }
                (covered, &base)
            } else {
                base = plane(f, w, h, bytes);
                (count(&base), &base)
            };
            if old == goal {
                continue;
            }
            let mut hist = [0; 256];
            for &a in source {
                hist[a as usize] += 1;
            }
            (old, hist)
        };
        if old == goal {
            continue;
        }
        let (pivot, error) = cutoff(&hist, threshold, goal);
        if error >= old.abs_diff(goal) {
            continue;
        }
        let dst = image.mip_mut(level).unwrap();
        changed += 1;
        // La même correction vaut pour tout le niveau.
        let table: [u8; 256] =
            std::array::from_fn(|a| (a * threshold as usize / pivot).min(255) as u8);
        let scale = |a: u8| table[a as usize];
        if f == DdsFormat::Rgba8 {
            for px in dst.chunks_exact_mut(4) {
                px[3] = scale(px[3]);
            }
            continue;
        }
        let stride = if f == DdsFormat::Bc1 { 8 } else { 16 };
        let across = w.div_ceil(4);
        let step = threshold.div_ceil(17);
        for (i, b) in dst.chunks_exact_mut(stride).enumerate() {
            if f == DdsFormat::Bc1 {
                let x = i % across * 4;
                let y = i / across * 4;
                encode_bc1(
                    b,
                    std::array::from_fn(|j| {
                        let k = (y + j / 4).min(h - 1) * w + (x + j % 4).min(w - 1);
                        base[k] as usize >= pivot
                    }),
                );
            } else if f == DdsFormat::Bc3 && b[2..8] == [0; 6] {
                // Les seize indices restent nuls après la correction du bloc uni.
                let a = scale(b[0]);
                b[..2].fill(a);
            } else {
                let values = block_alpha(f, b).map(scale);
                if f == DdsFormat::Bc3 {
                    encode_bc3(b, values, threshold);
                } else {
                    let mut bits = 0u64;
                    for (j, a) in values.into_iter().enumerate() {
                        let nibble = ((a as u16 + 8) / 17) as u8;
                        let code = if a >= threshold {
                            nibble.max(step)
                        } else {
                            nibble.min(step - 1)
                        };
                        bits |= (code as u64) << (4 * j);
                    }
                    b[..8].copy_from_slice(&bits.to_le_bytes());
                }
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    fn kept(img: &DdsImage, level: usize, threshold: u8) -> usize {
        let (w, h, b) = img.mip(level).unwrap();
        plane(img.format, w as usize, h as usize, b)
            .into_iter()
            .filter(|&v| v >= threshold)
            .count()
    }

    #[test]
    fn halving_rounds_the_same_way_as_an_uneven_reduction() {
        assert_eq!(reduce(&[0, 255, 0, 255, 0, 0, 0, 255], 4, 2, 1), [64, 128]);
        // Une colonne supplémentaire à droite doit encore compter.
        assert_eq!(
            reduce(&[0, 255, 0, 255, 255, 0, 0, 0, 255, 255], 5, 2, 1),
            [64, 170]
        );
    }

    #[test]
    fn every_binary_block_halves_like_its_alpha_plane() {
        // Les 65 536 masques possibles, répartis en lignes et en colonnes.
        let mut bytes = Vec::new();
        for mask in 0..=u16::MAX {
            let mut codes = 0u32;
            for i in 0..16 {
                let index = if mask >> i & 1 == 1 { 3 } else { i % 3 };
                codes |= index << (2 * i);
            }
            bytes.extend_from_slice(&[0, 0, 1, 0]);
            bytes.extend_from_slice(&codes.to_le_bytes());
        }
        let fine = plane(DdsFormat::Bc1, 1024, 1024, &bytes);
        let (half, kept) = half_mask(1024, 1024, &bytes);
        assert_eq!(kept, fine.iter().filter(|&&a| a != 0).count());
        assert_eq!(half, reduce(&fine, 1024, 512, 512));
        assert_eq!(holes(&[1, 0, 0, 0, 255, 255, 255, 255]), 0);
    }

    #[test]
    fn full_blocks_give_the_same_counts_as_their_alpha_plane() {
        let mut bytes: Vec<u8> = (0..256).map(|i| (i * 37 + 13) as u8).collect();
        bytes[2..8].fill(0);
        bytes[18..24].fill(255);
        for f in [DdsFormat::Bc2, DdsFormat::Bc3] {
            let mut expected = [0; 256];
            for a in plane(f, 16, 16, &bytes) {
                expected[a as usize] += 1;
            }
            assert_eq!(frequencies(f, &bytes), expected);
        }
    }

    #[test]
    fn bc3_prefers_the_first_exact_code_even_when_endpoints_coincide() {
        let mut b = [19; 16];
        for v in 0..=255 {
            encode_bc3(&mut b, [v; 16], 128);
            assert_eq!(&b[..8], &[v, v, 0, 0, 0, 0, 0, 0]);
        }
        let values = std::array::from_fn(|i| 128 - (i % 2) as u8);
        encode_bc3(&mut b, values, 128);
        let codes = u64::from_le_bytes(b[..8].try_into().unwrap()) >> 16;
        for i in 0..16 {
            assert_eq!((codes >> (3 * i)) & 7, i % 2);
        }
        assert_eq!(&b[8..], &[19; 8]);
    }

    #[test]
    fn dxt3_reaches_the_cutoff_without_touching_rgb_or_mip_zero() {
        let mut block = [0xa5; 16];
        block[..8].fill(0xf0);
        let mut small = block;
        small[..8].fill(0x50);
        let base = block.repeat(4);
        let mut img = DdsImage::from_levels(
            DdsFormat::Bc2,
            vec![(8, 8, base.clone()), (4, 4, small.to_vec())],
            true,
        );
        assert_eq!(kept(&img, 1, 100), 0);
        assert_eq!(correct(&mut img, 100), 1);
        assert_eq!(kept(&img, 1, 100), 8);
        assert_eq!(img.mip(0).unwrap().2, base);
        assert_eq!(&img.mip(1).unwrap().2[8..], &block[8..]);
        assert_eq!(correct(&mut img, 100), 0);
    }

    #[test]
    fn bc3_quantization_preserves_both_sides_and_partial_blocks() {
        assert_eq!(palette(0, 200), [0, 200, 40, 80, 120, 160, 0, 255]);
        let mut big = [0; 16];
        encode_bc3(
            &mut big,
            std::array::from_fn(|i| if i % 2 == 0 { 255 } else { 0 }),
            128,
        );
        let mut small = [71; 16];
        encode_bc3(
            &mut small,
            std::array::from_fn(|i| if i % 2 == 0 { 90 } else { 30 }),
            128,
        );
        let mut img = DdsImage::from_levels(
            DdsFormat::Bc3,
            vec![(4, 4, big.to_vec()), (2, 2, small.to_vec())],
            true,
        );
        assert_eq!(correct(&mut img, 128), 1);
        assert_eq!(kept(&img, 1, 128), 2);
        assert_eq!(&img.mip(1).unwrap().2[8..], &[71; 8]);
    }

    #[test]
    fn binary_alpha_uses_the_fine_silhouette_for_a_lost_mip() {
        let hole = [0, 0, 255, 255, 255, 255, 255, 255];
        let full = [255, 255, 0, 0, 0, 0, 0, 0];
        let base = [hole, full, full, hole].concat();
        for lower in [hole, full] {
            let mut img = DdsImage::from_levels(
                DdsFormat::Bc1,
                vec![(8, 8, base.clone()), (4, 4, lower.to_vec())],
                true,
            );
            assert_eq!(correct(&mut img, 128), 1);
            assert_eq!(kept(&img, 1, 128), 8);
            assert_eq!(img.mip(0).unwrap().2, base);
        }
    }

    #[test]
    fn an_accurate_chain_keeps_its_original_bytes() {
        let bytes = [5, 6, 7, 128, 8, 9, 10, 127].repeat(8);
        let mut img = DdsImage::from_levels(
            DdsFormat::Rgba8,
            vec![(4, 4, bytes.clone()), (2, 2, bytes[..16].to_vec())],
            true,
        );
        assert_eq!(correct(&mut img, 128), 0);
        assert_eq!(img.mip(1).unwrap().2, &bytes[..16]);
    }
}
