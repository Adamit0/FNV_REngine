//! Décodage des fichiers sonores du jeu vers des échantillons flottants.
//!
//! Trois familles cohabitent dans les archives, et le partage est net :
//!
//! | famille | où                                    | combien |
//! |---------|---------------------------------------|---------|
//! | WAV     | effets, pas, portes, interface        | 4 586   |
//! | OGG     | effets « lourds », voix, ambiances    | 63 211  |
//! | MP3     | musiques et chansons de radio         | ~5 000  |
//!
//! Les WAV sont décodés ici, à la main : les 1 808 fichiers examinés sont **tous** du PCM
//! 16 bits sans exception, mono ou stéréo, de 8 à 48 kHz. Écrire ces soixante lignes coûte moins
//! cher que d'expliquer pourquoi le moteur fait transiter le cas le plus courant — celui d'un pas
//! sur du sable, joué deux fois par seconde — par un démultiplexeur générique.
//!
//! Vorbis et MPEG, eux, ne sont pas des formats du jeu mais des standards de l'industrie, au même
//! titre que le PNG ou le zlib dont le moteur se sert déjà sans les réécrire.

use std::sync::Arc;

use symphonia::core::codecs::CodecParameters;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;

/// Un son décodé, prêt à être mélangé.
#[derive(Debug, Default)]
pub struct Clip {
    /// Échantillons entrelacés, entre -1 et 1.
    pub samples: Vec<f32>,
    pub channels: u16,
    /// Fréquence d'origine. Le mélangeur ne rééchantillonne pas à l'avance : il lit ce tableau à
    /// pas fractionnaire, ce qui donne d'un seul geste l'adaptation à la carte son et la variation
    /// de hauteur que réclament les sons marqués « hauteur variable ».
    pub rate: u32,
}

impl Clip {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1) as usize
    }

    pub fn seconds(&self) -> f32 {
        self.frames() as f32 / self.rate.max(1) as f32
    }

    /// La trame `frame`, ramenée à un seul canal.
    ///
    /// Un son qu'on veut placer dans l'espace ne peut pas garder ses deux canaux : c'est la
    /// position de la source qui doit décider ce qu'entend chaque oreille, pas le mixage d'origine.
    pub fn mono(&self, frame: usize) -> f32 {
        let n = self.channels.max(1) as usize;
        let at = frame * n;
        match self.samples.get(at..at + n) {
            Some(f) => f.iter().sum::<f32>() / n as f32,
            None => 0.0,
        }
    }

    /// La trame `frame` en stéréo, telle quelle si elle l'est déjà.
    pub fn stereo(&self, frame: usize) -> [f32; 2] {
        let n = self.channels.max(1) as usize;
        let at = frame * n;
        match (n, self.samples.get(at..at + n)) {
            (_, None) => [0.0; 2],
            (1, Some(f)) => [f[0], f[0]],
            (_, Some(f)) => [f[0], f[1]],
        }
    }
}

/// Décode un fichier sonore, quel que soit son format. `None` si rien ne sait le lire.
pub fn decode(bytes: &[u8]) -> Option<Arc<Clip>> {
    let clip = match bytes.get(..4) {
        Some(b"RIFF") => wav(bytes)?,
        _ => compressed(bytes)?,
    };
    (!clip.samples.is_empty()).then(|| Arc::new(clip))
}

/// Décode un WAV PCM entier.
///
/// Un RIFF est une suite de morceaux `[identifiant, taille, contenu]` ; seuls `fmt ` et `data`
/// nous intéressent, et rien ne garantit leur ordre ni qu'ils se suivent — certains fichiers du
/// jeu intercalent un `LIST` de métadonnées entre les deux.
fn wav(bytes: &[u8]) -> Option<Clip> {
    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut at = 12; // saute « RIFF », la taille, et « WAVE »

    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = bytes.get(at + 8..(at + 8 + size).min(bytes.len()))?;

        match id {
            b"fmt " if body.len() >= 16 => {
                let u16_at = |o: usize| u16::from_le_bytes([body[o], body[o + 1]]);
                let rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
                format = Some((u16_at(0), u16_at(2), rate, u16_at(14)));
            }
            b"data" => {
                let (tag, channels, rate, bits) = format?;
                // Tous les WAV du jeu sont du PCM. Refuser le reste plutôt que de le lire de
                // travers : un son muet se remarque, un son décodé au hasard hurle.
                if tag != 1 || channels == 0 {
                    return None;
                }
                let samples = match bits {
                    16 => body
                        .chunks_exact(2)
                        .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0)
                        .collect(),
                    8 => body.iter().map(|&s| (s as f32 - 128.0) / 128.0).collect(),
                    _ => return None,
                };
                return Some(Clip { samples, channels, rate });
            }
            _ => {}
        }
        // Les morceaux sont alignés sur deux octets : une taille impaire est suivie d'un octet
        // de bourrage qui ne compte pas dedans.
        at += 8 + size + (size & 1);
    }
    None
}

/// Décode un Vorbis ou un MPEG en déroulant tout le flux.
///
/// Charger le son entier plutôt que de le lire au fil de l'eau : le plus long fichier d'ambiance
/// fait quelques secondes, et une musique de quatre minutes tient dans 45 Mo une fois décodée —
/// à comparer aux textures du monde, qui en occupent plusieurs centaines.
fn compressed(bytes: &[u8]) -> Option<Clip> {
    let source = std::io::Cursor::new(bytes.to_vec());
    let stream = MediaSourceStream::new(Box::new(source), Default::default());

    let mut reader = symphonia::default::get_probe()
        .probe(&Hint::new(), stream, Default::default(), Default::default())
        .ok()?;

    let track = reader.default_track(TrackType::Audio)?;
    let id = track.id;
    let Some(CodecParameters::Audio(params)) = track.codec_params.clone() else {
        return None;
    };
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &Default::default())
        .ok()?;

    let mut clip = Clip::default();
    while let Ok(Some(packet)) = reader.next_packet() {
        if packet.track_id != id {
            continue;
        }
        let Ok(audio) = decoder.decode(&packet) else { continue };
        if clip.channels == 0 {
            clip.channels = audio.spec().channels().count() as u16;
            clip.rate = audio.spec().rate();
        }
        let start = clip.samples.len();
        clip.samples.resize(start + audio.samples_interleaved(), 0.0);
        audio.copy_to_slice_interleaved(&mut clip.samples[start..]);
    }

    (clip.channels > 0 && clip.rate > 0).then_some(clip)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fabrique un WAV PCM 16 bits, éventuellement précédé d'un morceau parasite.
    fn build_wav(channels: u16, rate: u32, frames: &[i16], junk: bool) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&1u16.to_le_bytes()); // PCM
        fmt.extend_from_slice(&channels.to_le_bytes());
        fmt.extend_from_slice(&rate.to_le_bytes());
        fmt.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        fmt.extend_from_slice(&(channels * 2).to_le_bytes());
        fmt.extend_from_slice(&16u16.to_le_bytes());

        let data: Vec<u8> = frames.iter().flat_map(|s| s.to_le_bytes()).collect();

        let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
        let mut chunk = |id: &[u8; 4], body: &[u8]| {
            out.extend_from_slice(id);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(body);
            if body.len() % 2 == 1 {
                out.push(0);
            }
        };
        chunk(b"fmt ", &fmt);
        if junk {
            // Taille impaire exprès : c'est le cas qui décale tout si le bourrage est oublié.
            chunk(b"LIST", b"INFOxyz");
        }
        chunk(b"data", &data);
        out
    }

    #[test]
    fn a_pcm_wav_gives_back_its_samples() {
        let raw = build_wav(1, 32000, &[0, 16384, -16384, 32767], false);
        let clip = decode(&raw).expect("WAV PCM 16 bits refusé");
        assert_eq!(clip.channels, 1);
        assert_eq!(clip.rate, 32000);
        assert_eq!(clip.frames(), 4);
        assert!((clip.mono(1) - 0.5).abs() < 1e-3, "second échantillon : {}", clip.mono(1));
        assert!((clip.mono(2) + 0.5).abs() < 1e-3);
    }

    /// Un morceau inconnu de taille impaire doit être sauté *avec* son octet de bourrage.
    #[test]
    fn an_unknown_chunk_does_not_shift_the_data() {
        let raw = build_wav(2, 44100, &[0, 0, 32767, -32768], true);
        let clip = decode(&raw).expect("WAV avec morceau intercalé refusé");
        assert_eq!(clip.channels, 2);
        assert_eq!(clip.frames(), 2);
        assert_eq!(clip.stereo(0), [0.0, 0.0]);
        assert!(clip.stereo(1)[0] > 0.99 && clip.stereo(1)[1] < -0.99);
    }

    /// Un son stéréo qu'on veut placer dans l'espace doit d'abord redevenir mono.
    #[test]
    fn a_stereo_clip_folds_down_to_one_channel() {
        let raw = build_wav(2, 48000, &[32767, -32768], false);
        let clip = decode(&raw).unwrap();
        assert!(clip.mono(0).abs() < 1e-3, "les deux canaux devaient s'annuler");
    }

    #[test]
    fn a_compressed_wav_is_refused_rather_than_played_wrong() {
        let mut raw = build_wav(1, 32000, &[1, 2, 3, 4], false);
        // Passe le format en ADPCM Microsoft : le moteur doit renoncer, pas improviser.
        raw[20] = 2;
        assert!(decode(&raw).is_none());
    }
}
