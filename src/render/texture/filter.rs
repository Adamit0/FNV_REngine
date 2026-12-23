//! Agrandissement ×2 des seules diffuses BC1 opaques sur le fil de préparation.
//! Les niveaux distants viennent toujours du fichier. Le second essai en
//! couleurs complètes passe les mêmes contrôles quelle que soit la taille.

use crate::formats::dds::{DdsFormat, DdsImage};
use crate::render::face::encode_block;
use image::{ImageBuffer, Pixel, Rgb, RgbImage, Rgba};

enum Method {
    Bc1,
    Direct,
    Detail,
}

/// Tester les trois échelles connues avant d'en créer une nouvelle. Un
/// motif périodique peut gagner à une échelle et perdre à la suivante.
fn checked(image: &DdsImage, method: Method) -> Option<RgbImage> {
    // Les quatre premiers niveaux seront contrôlés au décodage. Les
    // suivants restent dans la texture finale, sans passer par le filtre.
    for i in 4..image.mip_count() {
        if crate::formats::dds::bc1_punches_a_hole(image.mip(i as usize)?.2) {
            return None;
        }
    }
    let level = |i| {
        let (w, h, b) = image.mip(i)?;
        decode_as(w, h, b, if matches!(method, Method::Bc1) { bc1_palette } else { display_palette }, Rgb)
    };
    let mut small = level(3)?;
    for i in (0..3).rev() {
        let large = level(i)?;
        let (w, h) = large.dimensions();
        if (w, h) != (2 * small.width(), 2 * small.height()) || w % 8 + h % 8 != 0 {
            return None;
        }
        let trial = match method {
            Method::Bc1 => decode(w, h, &double(&small, false)?)?,
            Method::Direct => full(&small, Rgb)?,
            Method::Detail => refined(&small, Rgb)?,
        };
        let native = similarity(&large, &bilinear_image(&small));
        let candidate = similarity(&large, &trial);
        if candidate.0 - native.0 < 0.25 || candidate.1 - native.1 < 0.01 {
            return None;
        }
        small = large;
    }
    Some(small)
}

pub(super) fn generate(image: &DdsImage) -> Option<Vec<u8>> {
    double(&checked(image, Method::Bc1)?, true)
}

// Les essais de qualité travaillent en RGB. Pour le GPU, écrire l'alpha
// directement à la sortie du filtre ou du décodeur évite une image de plus.
fn opaque([r, g, b]: [u8; 3]) -> Rgba<u8> {
    Rgba([r, g, b, 255])
}

pub(super) fn direct(image: &DdsImage) -> Option<Vec<u8>> {
    Some(full(&checked(image, Method::Direct)?, opaque)?.into_raw())
}

pub(super) fn detail(image: &DdsImage) -> Option<Vec<u8>> {
    Some(refined(&checked(image, Method::Detail)?, opaque)?.into_raw())
}

/// Le GPU impose un format commun à tous les niveaux. Décoder ceux du fichier
/// sur le fil de préparation, sans les recalculer depuis le nouveau niveau.
pub(super) fn expand(image: &DdsImage) -> Option<DdsImage> {
    let mut levels = Vec::new();
    for i in 0..image.mip_count() {
        let (w, h, bytes) = image.mip(i as usize)?;
        levels.push((w, h, decode_as(w, h, bytes, display_palette, opaque)?.into_raw()));
    }
    Some(DdsImage::from_levels(DdsFormat::Rgba8, levels, false))
}

type Palette = fn(u16, u16) -> [Rgb<u8>; 4];

/// Garder les arrondis de l'encodeur et les décisions BC1 déjà en cache.
fn bc1_palette(a: u16, b: u16) -> [Rgb<u8>; 4] {
    // 31 et 63 sont impairs, donc la valeur à arrondir ne tombe jamais à mi-chemin.
    let [p, q] = [a, b].map(|v| {
        let scale = |n: u16, max: u16| (255 * n + max / 2) / max;
        [scale(v >> 11, 31), scale((v >> 5) & 63, 63), scale(v & 31, 31)]
    });
    let ramp = |l: u16, r: u16, d: u16| std::array::from_fn(|c| (l * p[c] + r * q[c] + u16::from(d == 3)) / d);
    [p, q, if a > b { ramp(2, 1, 3) } else { ramp(1, 1, 2) }, ramp(1, 2, 3)].map(|p| Rgb(p.map(|c| c as u8)))
}

fn display_palette(a: u16, b: u16) -> [Rgb<u8>; 4] {
    // Reproduire l'extension des bits du RGB565. La palette BC1 peut
    // différer d'une unité selon le GPU. Ces poids fixes restituent
    // les valeurs de la texture native sous Vulkan avec Mesa.
    let [p, q] = [a, b].map(|word| {
        let [r, g, b] = [word >> 11, (word >> 5) & 63, word & 31].map(i32::from);
        [(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2)]
    });
    let ramp = |w: i32| std::array::from_fn(|c| p[c] + (((q[c] - p[c]) * w) >> 8));
    let mid = std::array::from_fn(|c| (p[c] + q[c] + 1) / 2);
    [p, q, if a > b { ramp(85) } else { mid }, ramp(170)].map(|p| Rgb(p.map(|c| c as u8)))
}

fn unpack(block: &[u8; 8], palette: Palette) -> Option<[Rgb<u8>; 16]> {
    if crate::formats::dds::bc1_punches_a_hole(block) {
        return None;
    }
    let a = u16::from_le_bytes([block[0], block[1]]);
    let b = u16::from_le_bytes([block[2], block[3]]);
    let colors = palette(a, b);
    let codes = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
    Some(std::array::from_fn(|i| colors[((codes >> (2 * i)) & 3) as usize]))
}

fn decode(w: u32, h: u32, blocks: &[u8]) -> Option<RgbImage> {
    decode_as(w, h, blocks, bc1_palette, Rgb)
}

fn decode_as<P: Pixel<Subpixel = u8>>(
    w: u32,
    h: u32,
    blocks: &[u8],
    palette: Palette,
    color: impl Fn([u8; 3]) -> P,
) -> Option<ImageBuffer<P, Vec<u8>>> {
    // Les derniers niveaux d'un DDS descendent jusqu'à 1×1, dans un
    // bloc physique de 4×4. Une largeur de 96 passe aussi par 6 et 3.
    if !(1..=1024).contains(&w)
        || !(1..=1024).contains(&h)
        || blocks.len() != (w.div_ceil(4) * h.div_ceil(4) * 8) as usize
    {
        return None;
    }
    let mut pixels = ImageBuffer::new(w, h);
    let cols = w.div_ceil(4) as usize;
    let channels = P::CHANNEL_COUNT as usize;
    let stride = w as usize * channels;
    // Le zip s'arrête au bord droit ou inférieur, même pour un bloc partiel.
    let lines = blocks.as_chunks::<8>().0.chunks_exact(cols);
    for (line, dst) in lines.zip(pixels.as_mut().chunks_mut(4 * stride)) {
        for (x, block) in line.iter().enumerate() {
            let decoded = unpack(block, palette)?;
            for (row, colors) in dst.chunks_exact_mut(stride).zip(decoded.chunks_exact(4)) {
                let span = &mut row[4 * x * channels..];
                for (pixel, rgb) in span.chunks_exact_mut(channels).zip(colors) {
                    pixel.copy_from_slice(color(rgb.0).channels());
                }
            }
        }
    }
    Some(pixels)
}

// À un quart de texel, on renforce les poids de Catmull-Rom (−9, 111, 29, −3)
// en gardant la somme 128 et le barycentre 1/4 pour préserver les rampes.
// Les deux voisins directs bornent le résultat pour éviter les halos.
fn four([a, b, c, d, e, f]: [i32; 6]) -> [i32; 4] {
    let at =
        |a: i32, b: i32, c: i32, d: i32| (-15 * a + 121 * b + 27 * c - 5 * d).clamp(128 * b.min(c), 128 * b.max(c));
    [at(d, c, b, a), at(b, c, d, e), at(e, d, c, b), at(c, d, e, f)]
}

fn blocks(img: &RgbImage, mut emit: impl FnMut(u32, u32, &[[u8; 3]; 16]) -> Option<()>) -> Option<()> {
    let w = img.width() as usize;
    let h = img.height() as usize;
    let pixels = img.as_raw().as_chunks::<3>().0;
    let mut rows: [Vec<[[i32; 3]; 4]>; 6] = std::array::from_fn(|_| vec![[[0; 3]; 4]; w / 2]);
    let edge = |i: usize, n: usize| i.saturating_sub(2).min(n - 1);
    for y in (0..h).step_by(2) {
        // Deux nouvelles lignes suffisent après le premier bloc de 4×4.
        rows.rotate_left(2);
        for (k, line) in rows.iter_mut().enumerate().skip(if y == 0 { 0 } else { 4 }) {
            let row = &pixels[edge(y + k, h) * w..][..w];
            for (p, group) in line.iter_mut().enumerate() {
                let cols: [_; 6] = std::array::from_fn(|i| row[edge(2 * p + i, w)]);
                for c in 0..3 {
                    let v = four(cols.map(|rgb| i32::from(rgb[c])));
                    for i in 0..4 {
                        group[i][c] = v[i];
                    }
                }
            }
        }
        for (p, _) in rows[0].iter().enumerate() {
            let mut block = [[0; 3]; 16];
            for x in 0..4 {
                for c in 0..3 {
                    let values = four(std::array::from_fn(|i| rows[i][p][x][c]));
                    for j in 0..4 {
                        block[4 * j + x][c] = ((values[j] + 8192) >> 14) as u8;
                    }
                }
            }
            emit((p * 4) as u32, (y * 2) as u32, &block)?;
        }
    }
    Some(())
}

fn full<P: Pixel<Subpixel = u8>>(img: &RgbImage, color: impl Fn([u8; 3]) -> P) -> Option<ImageBuffer<P, Vec<u8>>> {
    let mut out = ImageBuffer::new(2 * img.width(), 2 * img.height());
    blocks(img, |x, y, block| {
        for (i, pixel) in block.iter().enumerate() {
            out.put_pixel(x + i as u32 % 4, y + i as u32 / 4, color(*pixel));
        }
        Some(())
    })?;
    Some(out)
}

/// Après deux refus, rapprocher la moyenne des quatre sorties du texel
/// source. Favoriser la diagonale dont les couleurs sont les plus proches,
/// sans sortir de la plage des quatre voisins ni modifier l'alpha.
fn refined<P: Pixel<Subpixel = u8>>(img: &RgbImage, color: impl Fn([u8; 3]) -> P) -> Option<ImageBuffer<P, Vec<u8>>> {
    let mut out = full(img, color)?;
    let (w, h) = (img.width() as usize, img.height() as usize);
    let source = img.as_raw().as_chunks::<3>().0;
    let pixel = |x: usize, y: usize| source[y * w + x].map(i32::from);
    let channels = P::CHANNEL_COUNT as usize;
    let stride = 2 * w * channels;
    let dst = out.as_mut();
    let round = |n: i32, d: i32| (n + n.signum() * (d / 2)) / d;
    let diff = |a: [i32; 3], b: [i32; 3]| (0..3).map(|c| (a[c] - b[c]).abs()).sum::<i32>();
    for y in 0..h {
        let ys = [y.saturating_sub(1), (y + 1).min(h - 1)];
        for x in 0..w {
            let xs = [x.saturating_sub(1), (x + 1).min(w - 1)];
            let a = pixel(x, y);
            let i = 2 * (y * stride + x * channels);
            let indices = [i, i + channels, i + stride, i + stride + channels];
            let bias: [_; 3] = std::array::from_fn(|c| {
                4 * a[c] - indices.iter().map(|&p| i32::from(dst[p + c])).sum::<i32>()
            });
            for (q, p) in indices.into_iter().enumerate() {
                let (u, v) = (xs[q % 2], ys[q / 2]);
                let (b, c, d) = (pixel(u, y), pixel(x, v), pixel(u, v));
                let (ad, bc) = (diff(a, d), diff(b, c));
                let weight = 64 * (bc - ad) / (ad + bc + 12);
                for k in 0..3 {
                    let cross = a[k] + d[k] - b[k] - c[k];
                    let delta = round(2 * bias[k] + round(weight * cross, 64), 16);
                    let lo = a[k].min(b[k]).min(c[k]).min(d[k]);
                    let hi = a[k].max(b[k]).max(c[k]).max(d[k]);
                    dst[p + k] = (i32::from(dst[p + k]) + delta).clamp(lo, hi) as u8;
                }
            }
        }
    }
    Some(out)
}

fn double(img: &RgbImage, check: bool) -> Option<Vec<u8>> {
    let sample = bilinear(img);
    let (mut loss, mut baseline) = (0u64, 0u64);
    let mut out = Vec::with_capacity((img.width() * img.height() * 2) as usize);
    blocks(img, |x, y, block| {
        let encoded = encode_block(&block.map(|rgb| rgb.map(f32::from)));
        if check {
            // Sans référence plus grande, borner la perte à l'encodage.
            // Si le bilinéaire approche mieux notre filtre que le BC1
            // produit, le niveau supplémentaire ne vaut pas son coût.
            let native = sample(x, y);
            for (i, pixel) in unpack(&encoded, bc1_palette)?.iter().enumerate() {
                for c in 0..3 {
                    let ideal = i32::from(block[i][c]);
                    loss += (i32::from(pixel[c]) - ideal).pow(2) as u64;
                    baseline += (i32::from(native[i][c]) - ideal).pow(2) as u64;
                }
            }
        }
        out.extend_from_slice(&encoded);
        Some(())
    })?;
    (!check || loss < baseline).then_some(out)
}

// PSNR sur les trois canaux et SSIM en luminance par fenêtres de 8×8.
fn similarity(a: &RgbImage, b: &RgbImage) -> (f64, f64) {
    let (w, h) = a.dimensions();
    debug_assert_eq!(b.dimensions(), (w, h));
    debug_assert_eq!(w % 8 + h % 8, 0);
    let a = a.as_raw().as_chunks::<3>().0;
    let b = b.as_raw().as_chunks::<3>().0;
    let mut err = 0u64;
    let mut sim = 0f64;
    let gray = |p: &[u8; 3]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
    for row in (0..h).step_by(8) {
        for col in (0..w).step_by(8) {
            let (mut x, mut y, mut xx, mut yy, mut xy) = (0., 0., 0., 0., 0.);
            // L'ordre des additions en virgule flottante reste celui des lignes.
            for line in row..row + 8 {
                let i = (line * w + col) as usize;
                for (p, q) in a[i..i + 8].iter().zip(&b[i..i + 8]) {
                    let (u, v) = (gray(p), gray(q));
                    x += u;
                    y += v;
                    xx += u * u;
                    yy += v * v;
                    xy += u * v;
                    for k in 0..3 {
                        err += u64::from(p[k].abs_diff(q[k])).pow(2);
                    }
                }
            }
            x /= 64.;
            y /= 64.;
            let (vx, vy, cov) = (xx / 64. - x * x, yy / 64. - y * y, xy / 64. - x * y);
            let (c1, c2) = (2.55f64.powi(2), 7.65f64.powi(2));
            sim += (2. * x * y + c1) * (2. * cov + c2) / ((x * x + y * y + c1) * (vx + vy + c2));
        }
    }
    let count = (w * h) as f64;
    let psnr = 10. * (255f64.powi(2) * 3. * count / (err as f64).max(1e-10)).log10();
    (psnr, sim * 64. / count)
}

// Le sampler sRGB interpole en lumière linéaire. À l'échelle ×2, le pixel
// central compte pour 9/16, ses deux voisins pour 3/16 et la diagonale pour 1/16.
fn bilinear(img: &RgbImage) -> impl Fn(u32, u32) -> [[u8; 3]; 16] + '_ {
    // Calculer la conversion non linéaire une fois. Le contrôle de qualité
    // examine jusqu'à 4 millions de texels pour une seule diffuse.
    static SRGB: std::sync::OnceLock<[u8; 65536]> = std::sync::OnceLock::new();
    let srgb = SRGB.get_or_init(|| {
        std::array::from_fn(|i| {
            let l = i as f32 / 65535.;
            let s = if l <= 0.0031308 { 12.92 * l } else { 1.055 * l.powf(1. / 2.4) - 0.055 };
            (s * 255.).round() as u8
        })
    });
    static LIGHT: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let light = LIGHT.get_or_init(|| std::array::from_fn(|i| {
        let s = i as f32 / 255.;
        let l = if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) };
        (65535. * l).round() as u32
    }));
    let (w, h) = (img.width() as usize, img.height() as usize);
    let pixels = img.as_raw().as_chunks::<3>().0;
    // Un bloc de sortie lit le même carré de 4×4. Convertir ses couleurs une seule fois.
    move |x, y| {
        let indices = |i: u32, n: usize| -> [usize; 4] {
            std::array::from_fn(|j| ((i / 2) as usize + j).saturating_sub(1).min(n - 1))
        };
        let xs = indices(x, w);
        let lines = indices(y, h).map(|j| {
            let row = &pixels[j * w..][..w];
            xs.map(|i| row[i].map(|c| light[c as usize]))
        });
        // Sur chaque axe, choisir le centre puis son voisin du côté du quart de texel.
        let pairs = [(1, 0), (1, 2), (2, 1), (2, 3)];
        std::array::from_fn(|i| {
            let (x, u) = pairs[i % 4];
            let (y, v) = pairs[i / 4];
            std::array::from_fn(|c| {
                let sum = 9 * lines[y][x][c] + 3 * (lines[v][x][c] + lines[y][u][c]) + lines[v][u][c];
                srgb[((sum + 8) / 16) as usize]
            })
        })
    }
}

fn bilinear_image(img: &RgbImage) -> RgbImage {
    let sample = bilinear(img);
    let (w, h) = (2 * img.width(), 2 * img.height());
    debug_assert_eq!(w % 4 + h % 4, 0);
    let mut image = RgbImage::new(w, h);
    let out = image.as_mut().as_chunks_mut::<3>().0;
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            for (k, line) in sample(x, y).chunks_exact(4).enumerate() {
                let i = (y as usize + k) * w as usize + x as usize;
                out[i..i + 4].copy_from_slice(line);
            }
        }
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(img: &RgbImage) -> Vec<u8> {
        img.pixels().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
    }

    #[test]
    fn cubic_preserves_a_ramp_and_never_overshoots_an_edge() {
        assert_eq!(four([0, 4, 8, 12, 16, 20]), [7, 9, 11, 13].map(|v| 128 * v));
        assert_eq!(four([255, 0, 0, 255, 255, 0]), [0, 22, 106, 128].map(|v| v * 255));
    }

    #[test]
    fn a_staircase_gains_one_opaque_level_unless_a_smaller_level_has_a_hole() {
        use image::{Rgba, RgbaImage, imageops};
        let chart = RgbaImage::from_fn(32, 32, |x, y| {
            let v = ((x / 8 + 4 * (y / 8)) * 19) as u8;
            Rgba([v, v, v, 255])
        });
        let mut levels = [32, 16, 8, 4].map(|n| {
            let mip = imageops::resize(&chart, n, n, imageops::FilterType::Triangle);
            (n, n, crate::render::face::encode_bc1(&mip, n))
        });
        let input = DdsImage::from_levels(DdsFormat::Bc1, levels.clone().into(), false);
        let extra = generate(&input).unwrap();
        assert!(decode(64, 64, &extra).is_some());
        let hole = [0, 0, 1, 0, 3, 0, 0, 0];
        let mut tail = levels.to_vec();
        tail.push((2, 2, hole.to_vec()));
        assert!(generate(&DdsImage::from_levels(DdsFormat::Bc1, tail, false)).is_none());
        levels[3].2.copy_from_slice(&hole);
        assert!(generate(&DdsImage::from_levels(DdsFormat::Bc1, levels.into(), false)).is_none());
    }

    #[test]
    fn small_color_steps_survive_without_a_second_bc1_quantization() {
        use image::{Rgba, RgbaImage, imageops};
        let chart = RgbaImage::from_fn(32, 32, |x, y| {
            let v = ((x / 3 + 4 * (y / 3)) * 4 % 96) as u8;
            Rgba([128 + v, 80 + v, 100 + v, 255])
        });
        let levels = [32, 16, 8, 4, 2, 1].map(|n| {
            let mip = imageops::resize(&chart, n, n, imageops::FilterType::Triangle);
            (n, n, crate::render::face::encode_bc1(&mip, n))
        });
        let mut image = DdsImage::from_levels(DdsFormat::Bc1, levels.into(), false);
        assert!(generate(&image).is_none());
        let extra = direct(&image).unwrap();
        let trial = full(&checked(&image, Method::Direct).unwrap(), Rgb).unwrap();
        assert_eq!(extra, rgba(&trial));
        assert_eq!(extra.len(), 64 * 64 * 4);
        assert!(extra.chunks_exact(4).all(|p| p[3] == 255));
        let expanded = expand(&image).unwrap();
        assert_eq!(expanded.format, DdsFormat::Rgba8);
        assert_eq!(expanded.mip_count(), 6);
        for i in 0..6 {
            let (w, h, data) = image.mip(i).unwrap();
            let expected = rgba(&decode_as(w, h, data, display_palette, Rgb).unwrap());
            assert_eq!(expanded.mip(i), Some((w, h, expected.as_slice())));
        }
        image.mip_mut(5).unwrap().copy_from_slice(&[0, 0, 1, 0, 3, 0, 0, 0]);
        assert!(direct(&image).is_none());
        assert!(detail(&image).is_none());
        assert!(expand(&image).is_none());
    }

    #[test]
    fn diagonal_steps_need_the_last_filter_and_still_require_opaque_mips() {
        use image::{RgbaImage, imageops};
        let chart = RgbaImage::from_fn(32, 32, |x, y| {
            let v = ((x + 4 * y) * 2 % 96) as u8;
            Rgba([128 + v, 80 + v, 100 + v, 255])
        });
        let mut levels = [32, 16, 8, 4].map(|n| {
            let mip = imageops::resize(&chart, n, n, imageops::FilterType::Triangle);
            (n, n, crate::render::face::encode_bc1(&mip, n))
        }).to_vec();
        let image = DdsImage::from_levels(DdsFormat::Bc1, levels.clone(), false);
        assert!(generate(&image).is_none() && direct(&image).is_none());
        let rgb = refined(&checked(&image, Method::Detail).unwrap(), Rgb).unwrap();
        assert_eq!(detail(&image).unwrap(), rgba(&rgb));
        levels.push((2, 2, vec![0, 0, 1, 0, 3, 0, 0, 0]));
        assert!(detail(&DdsImage::from_levels(DdsFormat::Bc1, levels, false)).is_none());
    }

    #[test]
    fn detail_preserves_flat_planes_and_the_range_of_each_channel() {
        let img = RgbImage::from_fn(12, 8, |x, y| Rgb([128, (4 * x + 8 * y) as u8, if x + y < 8 { 50 } else { 83 }]));
        let normal = full(&img, Rgb).unwrap();
        let refined = refined(&img, Rgb).unwrap();
        for (x, y, p) in refined.enumerate_pixels() {
            assert_eq!(p[0], 128);
            assert!((50..=83).contains(&p[2]));
            if (4..20).contains(&x) && (4..12).contains(&y) {
                assert_eq!(p[1], normal.get_pixel(x, y)[1]);
            }
        }
    }

    #[test]
    fn full_palette_and_midpoint_preserve_opaque_colors() {
        let colors = unpack(&[0, 248, 31, 0, 0xe4, 0, 0, 0], display_palette).unwrap();
        assert_eq!(colors[..4], [Rgb([255, 0, 0]), Rgb([0, 0, 255]), Rgb([170, 0, 84]), Rgb([85, 0, 169])]);
        let half = unpack(&[0, 0, 255, 255, 2, 0, 0, 0], display_palette).unwrap();
        assert_eq!(half[0], Rgb([128, 128, 128]));
    }

    #[test]
    fn bilinear_keeps_edges_and_interpolates_across_blocks_in_linear_light() {
        let img = RgbImage::from_fn(4, 2, |x, y| Rgb([if x < 2 { 0 } else { 255 }, (255 * y) as u8, 42]));
        let out = bilinear_image(&img);
        let horizontal = [0, 0, 0, 137, 225, 255, 255, 255];
        let vertical = [0, 137, 225, 255];
        for (x, y, p) in out.enumerate_pixels() {
            assert_eq!(p.0, [horizontal[x as usize], vertical[y as usize], 42]);
        }
    }

    #[test]
    fn partial_bc1_blocks_keep_their_rows() {
        let row = [0, 248, 0, 0, 0, 0, 0, 0, 224, 7, 0, 0, 0, 0, 0, 0];
        let mip = decode(6, 2, &row).unwrap();
        assert_eq!(mip.get_pixel(3, 1), &Rgb([255, 0, 0]));
        assert_eq!(mip.get_pixel(4, 1), &Rgb([0, 255, 0]));
        let image = DdsImage::from_levels(DdsFormat::Bc1, vec![(6, 2, row.to_vec())], false);
        assert_eq!(expand(&image).unwrap().mip(0).unwrap().2, rgba(&mip));
        assert!(decode(6, 2, &row[..8]).is_none());
    }

    #[test]
    fn a_solid_rectangular_texture_needs_no_new_level() {
        let solid = RgbImage::from_pixel(8, 4, Rgb([255, 0, 0]));
        let doubled = double(&solid, false).unwrap();
        assert_eq!(decode(16, 8, &doubled), Some(RgbImage::from_pixel(16, 8, Rgb([255, 0, 0]))));
        let levels = [32, 16, 8, 4].map(|n| (n, n, [255, 255, 0, 0, 0, 0, 0, 0].repeat((n * n / 16) as usize)));
        let flat = DdsImage::from_levels(DdsFormat::Bc1, levels.into(), false);
        assert!(generate(&flat).is_none());
        assert!(direct(&flat).is_none());
        assert!(decode(4, 4, &[0, 0, 1, 0, 3, 0, 0, 0]).is_none());
        assert!(decode(4, 4, &[0; 7]).is_none());
    }
}
