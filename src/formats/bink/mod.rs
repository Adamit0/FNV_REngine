//! Les vidéos Bink : la cinématique d'ouverture et les fins du jeu.
//!
//! New Vegas ne livre qu'une seule vidéo dans `Data\Video`, et c'est celle qui compte :
//! `FNVIntro.bik`, la narration de Ron Perlman sur la guerre de Hoover Dam — 8 692 images en
//! 1280x720 à 30 images par seconde (4 min 50), et une piste stéréo à 48 kHz. Le script de la
//! quête `VCG00` la lance par `PlayBink "FNVIntro.bik"` au tout début d'une nouvelle partie.
//!
//! **Pourquoi un décodeur à nous.** Le jeu s'appuie sur `binkw32.dll`, une bibliothèque 32 bits
//! qu'un moteur 64 bits ne peut pas charger, et aucune bibliothèque Rust ne lit ce format. Il est
//! heureusement simple, et entièrement documenté par la rétro-ingénierie publique (FFmpeg) : des
//! blocs 8x8 décrits chacun par un type — copié de l'image précédente, rempli d'une couleur, codé
//! en DCT comme du JPEG… — et des valeurs regroupées par nature en « paquets » compressés par de
//! petits arbres de Huffman à seize feuilles. Le son, lui, est une DCT par bandes critiques.
//!
//! Le fichier est révisé par une lettre, la quatrième de sa signature : `BIKi` pour celui du jeu.
//! Seul Bink 1 de la révision `d` à `k` est lu ; la très ancienne `b` et Bink 2 sont refusées.
//!
//! Ce module ne fait que décoder : il ne sait ni ce qu'est un écran ni ce qu'est une carte son.
//! La lecture au bon rythme est l'affaire de `game::movie`.

mod audio;
mod tables;
mod video;

pub use audio::AudioDecoder;
pub use video::{Frame, VideoDecoder};

/// La vidéo porte un plan alpha en plus des trois plans de couleur.
const FLAG_ALPHA: u32 = 0x0010_0000;

/// Drapeaux d'une piste audio.
const AUDIO_STEREO: u16 = 0x2000;
const AUDIO_DCT: u16 = 0x1000;

/// Une piste audio annoncée par l'en-tête.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioTrack {
    pub rate: u32,
    pub channels: u16,
    /// Codée par DCT (le cas du jeu) plutôt que par transformée de Fourier réelle.
    pub dct: bool,
}

/// L'en-tête d'un fichier Bink, et la table de ses images.
#[derive(Debug, Clone)]
pub struct Header {
    /// Quatrième lettre de la signature : `b'i'` pour `BIKi`.
    pub revision: u8,
    pub width: u32,
    pub height: u32,
    /// Cadence, en fraction : 30 000 030 / 1 000 000 pour la cinématique du jeu.
    pub fps_num: u32,
    pub fps_den: u32,
    pub alpha: bool,
    pub audio: Vec<AudioTrack>,
    /// Pour chaque image : début dans le fichier, longueur, et si c'est une image clé.
    pub frames: Vec<(usize, usize, bool)>,
}

impl Header {
    /// Durée d'une image, en secondes.
    pub fn frame_duration(&self) -> f64 {
        self.fps_den as f64 / self.fps_num.max(1) as f64
    }

    pub fn duration(&self) -> f64 {
        self.frames.len() as f64 * self.frame_duration()
    }
}

/// Lit l'en-tête et la table des images.
///
/// La table donne, pour chaque image, son début dans le fichier ; le bit de poids faible marque
/// les images clés, et la fin de la dernière est la taille du fichier.
pub fn parse_header(data: &[u8]) -> Result<Header, String> {
    let u32_at = |at: usize| -> Result<u32, String> {
        data.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "en-tête Bink tronqué".to_string())
    };
    let u16_at = |at: usize| -> Result<u16, String> {
        data.get(at..at + 2)
            .map(|b| u16::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "en-tête Bink tronqué".to_string())
    };

    match data.get(..3) {
        Some(b"BIK") => {}
        Some(b"KB2") => return Err("Bink 2 n'est pas pris en charge".into()),
        _ => return Err("ce n'est pas un fichier Bink".into()),
    }
    let revision = data[3];
    if !(b'd'..=b'k').contains(&revision) {
        return Err(format!("révision Bink « {} » non prise en charge", revision as char));
    }

    let file_size = (u32_at(4)? as usize + 8).min(data.len());
    let frame_count = u32_at(8)? as usize;
    if frame_count == 0 || frame_count > 1_000_000 {
        return Err(format!("nombre d'images invalide : {frame_count}"));
    }
    let width = u32_at(20)?;
    let height = u32_at(24)?;
    if width == 0 || height == 0 || width > 7680 || height > 4800 {
        return Err(format!("dimensions invalides : {width}x{height}"));
    }
    let (fps_num, fps_den) = (u32_at(28)?, u32_at(32)?);
    if fps_num == 0 || fps_den == 0 {
        return Err("cadence nulle".into());
    }
    let flags = u32_at(36)?;
    let track_count = u32_at(40)? as usize;
    if track_count > 256 {
        return Err(format!("{track_count} pistes audio annoncées"));
    }

    let mut at = 44;
    if revision == b'k' {
        at += 4; // champ ajouté par la révision k, sans usage connu
    }
    at += 4 * track_count; // taille maximale décodée de chaque piste
    let mut audio = Vec::with_capacity(track_count);
    for _ in 0..track_count {
        let rate = u16_at(at)? as u32;
        let flags = u16_at(at + 2)?;
        audio.push(AudioTrack {
            rate,
            channels: if flags & AUDIO_STEREO != 0 { 2 } else { 1 },
            dct: flags & AUDIO_DCT != 0,
        });
        at += 4;
    }
    at += 4 * track_count; // identifiants des pistes

    let mut frames = Vec::with_capacity(frame_count);
    let mut next = u32_at(at)?;
    for i in 0..frame_count {
        let start = next;
        next = match i + 1 == frame_count {
            true => file_size as u32,
            false => u32_at(at + 4 * (i + 1))?,
        };
        let (begin, end) = ((start & !1) as usize, (next & !1) as usize);
        if end <= begin || end > data.len() {
            return Err(format!("table des images incohérente à l'image {i}"));
        }
        frames.push((begin, end - begin, start & 1 != 0));
    }

    Ok(Header {
        revision,
        width,
        height,
        fps_num,
        fps_den,
        alpha: flags & FLAG_ALPHA != 0,
        audio,
        frames,
    })
}

/// Une image du fichier, découpée : un paquet par piste audio, puis la vidéo.
pub struct Packet<'a> {
    pub audio: Vec<&'a [u8]>,
    pub video: &'a [u8],
}

/// Découpe l'image `index`. Chaque piste audio est précédée de sa longueur ; un paquet de moins
/// de quatre octets ne porte pas de son.
pub fn packet<'a>(data: &'a [u8], header: &Header, index: usize) -> Option<Packet<'a>> {
    let &(start, size, _) = header.frames.get(index)?;
    let mut rest = data.get(start..start + size)?;
    let mut audio = Vec::with_capacity(header.audio.len());
    for _ in 0..header.audio.len() {
        let len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let body = rest.get(4..4 + len)?;
        audio.push(body);
        rest = &rest[4 + len..];
    }
    Some(Packet { audio, video: rest })
}

/// Lecteur de bits, poids faible en tête : c'est l'ordre de Bink, à l'inverse de MPEG.
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    /// Position en bits.
    pos: usize,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// Les 32 bits suivants sans avancer, complétés de zéros après la fin.
    #[inline]
    fn window(&self) -> u64 {
        let byte = self.pos >> 3;
        let mut buf = [0u8; 8];
        if let Some(chunk) = self.data.get(byte..byte + 8) {
            buf.copy_from_slice(chunk);
        } else if byte < self.data.len() {
            let tail = &self.data[byte..];
            buf[..tail.len()].copy_from_slice(tail);
        }
        u64::from_le_bytes(buf) >> (self.pos & 7)
    }

    /// Lit `n` bits, de 0 à 32.
    #[inline]
    pub fn read(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let value = (self.window() & ((1u64 << n) - 1)) as u32;
        self.pos += n as usize;
        value
    }

    #[inline]
    pub fn bit(&mut self) -> bool {
        self.read(1) != 0
    }

    #[inline]
    pub fn peek(&self, n: u32) -> u32 {
        (self.window() & ((1u64 << n) - 1)) as u32
    }

    #[inline]
    pub fn skip(&mut self, n: usize) {
        self.pos += n;
    }

    /// Bits restants ; négatif si on a lu au-delà de la fin.
    #[inline]
    pub fn left(&self) -> isize {
        (self.data.len() * 8) as isize - self.pos as isize
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    /// Avance jusqu'au prochain multiple de 32 bits.
    pub fn align32(&mut self) {
        let rest = self.pos & 31;
        if rest != 0 {
            self.pos += 32 - rest;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_are_read_least_significant_first() {
        let mut bits = Bits::new(&[0b1010_0110, 0xFF]);
        assert_eq!(bits.read(1), 0);
        assert_eq!(bits.read(2), 0b11);
        assert_eq!(bits.read(5), 0b10100);
        assert_eq!(bits.read(4), 0xF);
        assert_eq!(bits.left(), 4);
        bits.align32();
        assert_eq!(bits.position(), 32);
        assert!(bits.left() < 0);
        // Au-delà de la fin : des zéros, jamais de panique.
        assert_eq!(bits.read(16), 0);
    }

    /// Un en-tête minimal, une image et une piste stéréo : les champs tombent où il faut.
    #[test]
    fn the_header_and_frame_table_are_read() {
        let mut file = Vec::new();
        file.extend_from_slice(b"BIKi");
        let fields: [u32; 10] = [0, 2, 100, 2, 320, 240, 30, 1, 0, 1];
        for f in fields {
            file.extend_from_slice(&f.to_le_bytes());
        }
        file.extend_from_slice(&4096u32.to_le_bytes()); // taille max décodée
        file.extend_from_slice(&48000u16.to_le_bytes());
        file.extend_from_slice(&0x3000u16.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes()); // identifiant de piste
        let table_at = file.len();
        let first = table_at + 8;
        file.extend_from_slice(&((first as u32) | 1).to_le_bytes());
        file.extend_from_slice(&((first + 12) as u32).to_le_bytes());
        // Image 0 : 4 octets de longueur audio, 4 octets d'audio, 4 de vidéo.
        file.extend_from_slice(&4u32.to_le_bytes());
        file.extend_from_slice(&[1, 2, 3, 4]);
        file.extend_from_slice(&[9, 9, 9, 9]);
        // Image 1 : pas de son.
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&[7, 7]);
        let size = (file.len() - 8) as u32;
        file[4..8].copy_from_slice(&size.to_le_bytes());

        let header = parse_header(&file).unwrap();
        assert_eq!((header.width, header.height, header.revision), (320, 240, b'i'));
        assert_eq!(header.audio, vec![AudioTrack { rate: 48000, channels: 2, dct: true }]);
        assert_eq!(header.frames.len(), 2);
        assert!(header.frames[0].2, "la première image est une image clé");
        assert!(!header.frames[1].2);

        let p = packet(&file, &header, 0).unwrap();
        assert_eq!(p.audio, vec![&[1u8, 2, 3, 4][..]]);
        assert_eq!(p.video, &[9, 9, 9, 9]);
        let p = packet(&file, &header, 1).unwrap();
        assert_eq!(p.audio, vec![&[] as &[u8]]);
        assert_eq!(p.video, &[7, 7]);
    }
}
