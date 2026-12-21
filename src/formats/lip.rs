//! Synchronisation d'une réplique de New Vegas. Le .lip voisin du son
//! contient trente images par seconde, parfois dès avant le début du son.
//! L'ordre des voies ne suit pas celui des morphes dans les fichiers .tri.

use std::sync::Arc;

/// Seize phonèmes, deux paupières, six mouvements des sourcils, quatre
/// directions du regard, deux plissements des yeux. Les voies 18 à 21 et
/// 28 à 29 sont déduites de leur ordre, muettes dans les 17 extraits vérifiés.
pub const NAMES: [&str; 30] = [
    "Aah",
    "BigAah",
    "BMP",
    "ChJSh",
    "DST",
    "Ee",
    "Eh",
    "FV",
    "I",
    "K",
    "N",
    "Oh",
    "OohQ",
    "R",
    "Th",
    "W",
    "BlinkLeft",
    "BlinkRight",
    "BrowDownLeft",
    "BrowDownRight",
    "BrowInLeft",
    "BrowInRight",
    "BrowUpLeft",
    "BrowUpRight",
    "LookDown",
    "LookLeft",
    "LookRight",
    "LookUp",
    "SquintLeft",
    "SquintRight",
];

pub type Weights = [f32; NAMES.len()];
const FRAME: usize = 33 * 4;

#[derive(Debug, Clone)]
pub struct Lip {
    start: i32,
    frames: Arc<[Weights]>,
}

impl Lip {
    /// Les poses sont échantillonnées à l'horloge de la phrase en cours.
    /// Une avance rapide ne laisse donc aucune image en attente.
    pub fn sample(&self, seconds: f32) -> Option<Weights> {
        let at = seconds * 30. - self.start as f32;
        if !(0.0..self.frames.len() as f32).contains(&at) {
            return None;
        }
        let i = at as usize;
        let a = self.frames[i];
        let b = self.frames.get(i + 1).unwrap_or(&[0.; NAMES.len()]);
        Some(std::array::from_fn(|k| a[k] + (b[k] - a[k]) * at.fract()))
    }
}

/// En-tête de 12 octets, mais la taille annoncée dépasse de 16 celle du
/// corps déplié. Un octet nul introduit un nombre de zéros sur deux octets.
/// Borner la taille avant d'allouer, même si toute la suite est compacte.
pub fn parse(bytes: &[u8]) -> Option<Lip> {
    let (header, mut packed) = bytes.split_at_checked(12)?;
    let word = |at| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
    if word(0) != 1 || word(8) != 1 {
        return None;
    }
    let size = (word(4) as usize).checked_sub(16)?;
    let count = size.checked_sub(8)? / FRAME;
    // Vingt minutes pour une seule phrase.
    if !(1..=30 * 60 * 20).contains(&count) || 8 + count * FRAME != size {
        return None;
    }
    let mut body = Vec::with_capacity(size);
    while let Some((&byte, rest)) = packed.split_first() {
        packed = rest;
        if body.len() == size {
            return None;
        }
        if byte != 0 {
            body.push(byte);
        } else {
            let (run, rest) = packed.split_at_checked(2)?;
            packed = rest;
            let n = u16::from_le_bytes(run.try_into().ok()?) as usize;
            if n == 0 || n > size - body.len() {
                return None;
            }
            body.resize(body.len() + n, 0);
        }
    }
    if body.len() != size || u32::from_le_bytes(body[..4].try_into().ok()?) as usize != count {
        return None;
    }
    let start = i32::from_le_bytes(body[4..8].try_into().ok()?);
    let mut frames = Vec::with_capacity(count);
    for raw in body[8..].as_chunks::<FRAME>().0 {
        let mut frame = [0.; NAMES.len()];
        // Les trois dernières voies signées ne sont pas des morphes du visage.
        // La rotation de la tête reste l'affaire du squelette.
        for (k, &b) in raw.as_chunks::<4>().0.iter().enumerate() {
            let v = f32::from_le_bytes(b);
            if !v.is_finite() {
                return None;
            }
            if let Some(weight) = frame.get_mut(k) {
                // Les sourcils peuvent dépasser 1 sur les enregistrements du jeu.
                *weight = v.clamp(0., 1.5);
            }
        }
        frames.push(frame);
    }
    Some(Lip { start, frames: frames.into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(start: i32) -> Vec<u8> {
        let mut encoded = Vec::new();
        for n in [1u32, 24 + 2 * FRAME as u32, 1] {
            encoded.extend(n.to_le_bytes());
        }
        let mut body = 2u32.to_le_bytes().to_vec();
        body.extend(start.to_le_bytes());
        body.resize(8 + 2 * FRAME, 0);
        body[8..12].copy_from_slice(&1f32.to_le_bytes());
        body[8 + FRAME + 64..8 + FRAME + 68].copy_from_slice(&0.75f32.to_le_bytes());
        for span in body.chunk_by(|a, b| (*a == 0) == (*b == 0)) {
            if span[0] == 0 {
                encoded.push(0);
                encoded.extend((span.len() as u16).to_le_bytes());
            } else {
                encoded.extend(span);
            }
        }
        encoded
    }

    #[test]
    fn signed_start_and_fractional_frames_follow_the_sound_clock() {
        let early = parse(&example(-1)).unwrap();
        let late = parse(&example(1)).unwrap();
        assert_eq!(early.sample(0.).unwrap()[16], 0.75);
        assert!(late.sample(0.).is_none());
        assert_eq!(late.sample(1. / 30.).unwrap()[0], 1.);
        let between = late.sample(1.5 / 30.).unwrap();
        assert_eq!((between[0], between[16]), (0.5, 0.375));
        assert!(late.sample(3. / 30.).is_none());
        assert!(late.sample(f32::NAN).is_none());
        assert_eq!(late.sample(1. / 30.).unwrap()[0], 1.);
    }

    #[test]
    fn truncated_or_impossible_runs_cannot_move_a_face() {
        let b = example(-1);
        for i in 0..b.len() {
            assert!(parse(&b[..i]).is_none());
        }
        for i in [0, 4, 8, 12, 14] {
            let mut bad = b.clone();
            bad[i..i + 2].fill(255);
            assert!(parse(&bad).is_none());
        }
        let mut extra = b;
        extra.push(1);
        assert!(parse(&extra).is_none());
    }
}
