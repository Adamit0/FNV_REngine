//! Anticiper uniquement les LAND compressés. Le parcours principal reste
//! seul à interpréter les groupes, les cellules et l'ordre des records.

use super::{FLAG_COMPRESSED, HEADER_SIZE, u32_at};
use flate2::{Decompress, FlushDecompress, Status};
use rayon::prelude::*;

#[derive(Default)]
pub(super) struct Batch(std::vec::IntoIter<(usize, Option<Vec<u8>>)>);

// Au plus 16 Mio de corps décompressés, indépendamment des tailles annoncées.
const COUNT: usize = 256;
const LIMIT: usize = 64 * 1024;

// Si toute la zone tiendrait dans un lot, anticiper aux quatre coins de
// la carte décompresserait surtout du terrain qui ne sera jamais demandé.
pub(super) fn worth_prefetching(radius: Option<i32>) -> bool {
    radius.is_none_or(|r| (2 * r.max(0) as usize + 1).saturating_pow(2) >= COUNT)
}

impl Batch {
    pub(super) fn take(&mut self, data: &[u8], start: usize) -> Option<Vec<u8>> {
        // Le lecteur peut avoir sauté un ou plusieurs LAND hors de sa zone.
        while self.0.as_slice().first().is_some_and(|(pos, _)| *pos < start) {
            self.0.next();
        }
        if self.0.len() == 0 {
            if rayon::current_num_threads() == 1 {
                return None;
            }
            self.refill(data, start);
        }
        let (pos, bytes) = self.0.next()?;
        if start == pos { bytes } else { None }
    }

    fn refill(&mut self, data: &[u8], start: usize) {
        // Lire seulement les tailles des en-têtes. Limiter aussi la distance
        // parcourue quand deux terrains sont très éloignés dans le fichier.
        let mut pos = start;
        let mut records = Vec::new();
        while records.len() < COUNT && pos - start < 4 * 1024 * 1024 {
            let Some(h) = data[pos..].first_chunk::<HEADER_SIZE>() else { break };
            let offset = pos;
            pos += HEADER_SIZE;
            if &h[..4] == b"GRUP" {
                continue;
            }
            let len = u32_at(h, 4) as usize;
            let Some(raw) = data[pos..].get(..len) else { break };
            if &h[..4] == b"LAND" && u32_at(h, 8) & FLAG_COMPRESSED != 0 {
                records.push((offset, raw));
            }
            pos += len;
        }
        if records.len() < 8 {
            self.0 = records.into_iter().map(|(offset, _)| (offset, None)).collect::<Vec<_>>().into_iter();
            return;
        }
        self.0 = records
            .into_par_iter()
            .with_min_len(4)
            .map_init(decoder, |z, (offset, raw)| (offset, decode(z, raw)))
            .collect::<Vec<_>>()
            .into_iter();
    }
}

// En release, intégrer le constructeur de miniz à la division récursive de Rayon
// réservait 53 Kio par niveau sur x86-64, même avant de décompresser. Plusieurs
// lectures simultanées suffisaient à épuiser une pile de 1 Mio. Le temporaire
// ne doit exister qu'à la feuille, le temps de construire le décompresseur.
#[inline(never)]
fn decoder() -> Decompress {
    Decompress::new(true)
}

// Une seule tentative, sans agrandissement du tampon. Une taille douteuse,
// un flux court ou une somme fausse repassent par le lecteur habituel.
fn decode(z: &mut Decompress, raw: &[u8]) -> Option<Vec<u8>> {
    let payload = raw.get(4..)?;
    let size = u32_at(raw, 0) as usize;
    if size == 0 || size >= LIMIT || payload.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::with_capacity(size + 1);
    z.reset(true);
    let status = z.decompress_vec(payload, &mut bytes, FlushDecompress::Finish).ok()?;
    (status == Status::StreamEnd && bytes.len() == size).then_some(bytes)
}
