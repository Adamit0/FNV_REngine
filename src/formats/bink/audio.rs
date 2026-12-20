//! Le son d'une vidéo Bink.
//!
//! Chaque bloc porte 2 048 échantillons par canal sous forme de coefficients de DCT, quantifiés
//! par **bandes critiques** — les 25 bandes dans lesquelles l'oreille découpe le spectre, étroites
//! dans les graves et larges dans les aigus. Un bloc chevauche le suivant d'un seizième
//! (128 échantillons à 48 kHz) : le raccord se fait par un fondu linéaire, sans quoi chaque
//! frontière de bloc s'entendrait comme un léger clic, vingt-cinq fois par seconde.
//!
//! Seule la variante DCT est lue : c'est celle de la cinématique du jeu (drapeaux `0x7000`).

use std::f32::consts::PI;

use super::tables::CRITICAL_FREQS;
use super::{AudioTrack, Bits};

/// Longueurs de plage des coefficients nuls, en groupes de huit.
const RLE_LENGTHS: [usize; 16] = [2, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 32, 64];

/// Canaux par bloc : au-delà, un paquet en enchaîne plusieurs.
const BLOCK_CHANNELS: usize = 2;

pub struct AudioDecoder {
    channels: usize,
    rate: u32,
    frame_len: usize,
    overlap: usize,
    root: f32,
    quant_table: [f32; 96],
    /// Début de chaque bande, en coefficients ; le dernier est `frame_len`.
    bands: Vec<usize>,
    /// Fin du bloc précédent, par canal, pour le fondu de raccord.
    previous: Vec<Vec<f32>>,
    first: bool,
    dct: Dct3,
    coeffs: Vec<f32>,
    out: Vec<Vec<f32>>,
}

impl AudioDecoder {
    pub fn new(track: &AudioTrack) -> Result<Self, String> {
        if !track.dct {
            return Err("son Bink par transformée de Fourier réelle : non pris en charge".into());
        }
        let channels = track.channels.clamp(1, 6) as usize;
        let rate = track.rate;
        let frame_bits = match rate {
            r if r < 22050 => 9,
            r if r < 44100 => 10,
            _ => 11,
        };
        let frame_len = 1usize << frame_bits;
        let overlap = frame_len / 16;
        let half = (rate as usize + 1) / 2;
        let root = frame_len as f32 / ((frame_len as f32).sqrt() * 32768.0);
        // 0,066399999 / log10(e) : chaque pas de quantification vaut 0,66 dB.
        let quant_table = std::array::from_fn(|i| (i as f32 * 0.152_891_65).exp() * root);

        let mut num_bands = 1;
        while num_bands < 25 {
            if half <= CRITICAL_FREQS[num_bands - 1] as usize {
                break;
            }
            num_bands += 1;
        }
        let mut bands = vec![2usize];
        for i in 1..num_bands {
            bands.push((CRITICAL_FREQS[i - 1] as usize * frame_len / half) & !1);
        }
        bands.push(frame_len);

        Ok(Self {
            channels,
            rate,
            frame_len,
            overlap,
            root,
            quant_table,
            bands,
            previous: vec![vec![0.0; overlap]; channels],
            first: true,
            dct: Dct3::new(frame_len),
            coeffs: vec![0.0; frame_len],
            out: vec![vec![0.0; frame_len]; channels],
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Décode le paquet audio d'une image et ajoute ses échantillons, entrelacés, à `samples`.
    pub fn decode(&mut self, packet: &[u8], samples: &mut Vec<f32>) -> Result<(), String> {
        if packet.len() < 4 {
            return Ok(());
        }
        let mut bits = Bits::new(packet);
        bits.skip(32); // taille décodée annoncée
        while bits.left() > 0 {
            let mut offset = 0;
            while offset < self.channels {
                let count = BLOCK_CHANNELS.min(self.channels - offset);
                self.block(&mut bits, offset, count)?;
                offset += BLOCK_CHANNELS;
                bits.align32();
            }
            let kept = self.frame_len - self.overlap;
            samples.reserve(kept * self.channels);
            for i in 0..kept {
                for ch in 0..self.channels {
                    samples.push(self.out[ch][i].clamp(-1.0, 1.0));
                }
            }
        }
        Ok(())
    }

    fn block(&mut self, bits: &mut Bits, offset: usize, count: usize) -> Result<(), String> {
        let frame_len = self.frame_len;
        bits.skip(2);
        for ch in offset..offset + count {
            if bits.left() < 58 {
                return Err("bloc audio tronqué".into());
            }
            let coeffs = &mut self.coeffs;
            coeffs[0] = read_float(bits) * self.root;
            coeffs[1] = read_float(bits) * self.root;

            let num_bands = self.bands.len() - 1;
            let mut quant = [0f32; 25];
            for q in quant.iter_mut().take(num_bands) {
                *q = self.quant_table[(bits.read(8) as usize).min(95)];
            }

            let mut k = 0usize;
            let mut q = quant[0];
            let mut i = 2usize;
            while i < frame_len {
                let j = match bits.bit() {
                    true => i + RLE_LENGTHS[bits.read(4) as usize] * 8,
                    false => i + 8,
                }
                .min(frame_len);
                let width = bits.read(4);
                if width == 0 {
                    coeffs[i..j].fill(0.0);
                    i = j;
                    while self.bands[k] < i {
                        q = quant[k];
                        k += 1;
                    }
                } else {
                    while i < j {
                        if self.bands[k] == i {
                            q = quant[k];
                            k += 1;
                        }
                        let c = bits.read(width);
                        coeffs[i] = match c {
                            0 => 0.0,
                            c if bits.bit() => -q * c as f32,
                            c => q * c as f32,
                        };
                        i += 1;
                    }
                }
            }

            coeffs[0] *= 2.0;
            self.dct.run(coeffs, &mut self.out[ch]);
            // La DCT d'origine rend sa somme divisée par n/2. Mesuré contre la référence sur toute
            // la cinématique : facteur 1/1024 exactement, et 132 dB d'écart signal/bruit ensuite —
            // l'arrondi des flottants, rien d'autre.
            let norm = 2.0 / frame_len as f32;
            for v in self.out[ch].iter_mut() {
                *v *= norm;
            }
        }

        // Raccord avec le bloc précédent, puis mise de côté de la fin de celui-ci.
        for ch in offset..offset + count {
            let total = (self.overlap * count) as f32;
            if !self.first {
                for i in 0..self.overlap {
                    let j = (ch - offset + i * count) as f32;
                    self.out[ch][i] = (self.previous[ch][i] * (total - j) + self.out[ch][i] * j) / total;
                }
            }
            let tail = frame_len - self.overlap;
            self.previous[ch].copy_from_slice(&self.out[ch][tail..]);
        }
        self.first = false;
        Ok(())
    }
}

/// Un flottant codé sur 29 bits : exposant sur 5, mantisse sur 23, signe.
fn read_float(bits: &mut Bits) -> f32 {
    let power = bits.read(5) as i32;
    let mantissa = bits.read(23) as f32;
    let f = mantissa * 2f32.powi(power - 23);
    if bits.bit() { -f } else { f }
}

/// DCT de type III (l'inverse de la DCT-II) sur `n` points, par une FFT complexe de même taille :
///
/// `y[m] = X[0]/2 + Σ_{k≥1} X[k] cos(πk(2m+1) / 2n)`
///
/// Calculée directement, elle coûterait n² = 4 millions de multiplications par bloc et par canal,
/// cent fois par seconde ; la FFT la ramène à n log n.
struct Dct3 {
    n: usize,
    /// `e^{iπk/2n}`, la rotation qui ramène la DCT à une FFT.
    rotation: Vec<(f32, f32)>,
    /// `e^{2πik/n}` pour la FFT inverse.
    twiddles: Vec<(f32, f32)>,
    buffer: Vec<(f32, f32)>,
}

impl Dct3 {
    fn new(n: usize) -> Self {
        assert!(n.is_power_of_two());
        Self {
            n,
            rotation: (0..n).map(|k| angle(PI * k as f32 / (2 * n) as f32)).collect(),
            twiddles: (0..n / 2).map(|k| angle(2.0 * PI * k as f32 / n as f32)).collect(),
            buffer: vec![(0.0, 0.0); n],
        }
    }

    fn run(&mut self, x: &[f32], y: &mut [f32]) {
        let n = self.n;
        // V[k] = e^{iπk/2n} (X[k] - i X[n-k]), avec X[n] = 0.
        for k in 0..n {
            let re = x[k];
            let im = if k == 0 { 0.0 } else { -x[n - k] };
            let (c, s) = self.rotation[k];
            self.buffer[k] = (re * c - im * s, re * s + im * c);
        }
        fft_inverse(&mut self.buffer, &self.twiddles);
        // Les échantillons pairs sont dans la première moitié, les impairs à rebours.
        for m in 0..n / 2 {
            y[2 * m] = self.buffer[m].0 * 0.5;
            y[2 * m + 1] = self.buffer[n - 1 - m].0 * 0.5;
        }
    }
}

fn angle(a: f32) -> (f32, f32) {
    (a.cos(), a.sin())
}

/// FFT inverse non normalisée, en place : `x[m] ← Σ x[k] e^{2πikm/n}`.
fn fft_inverse(data: &mut [(f32, f32)], twiddles: &[(f32, f32)]) {
    let n = data.len();
    // Permutation par inversion des bits.
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            data.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = n / len;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wr, wi) = twiddles[k * step];
                let (ar, ai) = data[start + k];
                let (br, bi) = data[start + k + len / 2];
                let (tr, ti) = (br * wr - bi * wi, br * wi + bi * wr);
                data[start + k] = (ar + tr, ai + ti);
                data[start + k + len / 2] = (ar - tr, ai - ti);
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La DCT par FFT rend exactement la somme de cosinus qu'elle remplace.
    #[test]
    fn the_fast_dct_matches_the_definition() {
        let n = 64;
        let x: Vec<f32> = (0..n).map(|k| ((k * 37 % 11) as f32 - 5.0) * 0.1).collect();
        let mut fast = vec![0.0; n];
        Dct3::new(n).run(&x, &mut fast);
        for (m, &got) in fast.iter().enumerate() {
            let mut want = x[0] / 2.0;
            for (k, &xk) in x.iter().enumerate().skip(1) {
                want += xk * (PI * k as f32 * (2 * m + 1) as f32 / (2 * n) as f32).cos();
            }
            assert!((got - want).abs() < 1e-4, "m={m} : {got} contre {want}");
        }
    }

    /// À 48 kHz, 25 bandes de 2 à 2 048 coefficients, croissantes.
    #[test]
    fn the_bands_cover_the_spectrum() {
        let d = AudioDecoder::new(&AudioTrack { rate: 48000, channels: 2, dct: true }).unwrap();
        assert_eq!(d.frame_len, 2048);
        assert_eq!(d.overlap, 128);
        assert_eq!(d.bands.len(), 26);
        assert_eq!(d.bands[0], 2);
        assert_eq!(*d.bands.last().unwrap(), 2048);
        assert!(d.bands.windows(2).all(|w| w[0] <= w[1]), "{:?}", d.bands);
    }
}
