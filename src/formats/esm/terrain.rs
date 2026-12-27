//! Lecture du relief. À l'entrée en jeu, les cellules sont choisies après
//! fusion des plugins. Les lectures complètes gardent leur avance par lots.

use super::{FLAG_COMPRESSED, HEADER_SIZE, u32_at};
use flate2::{Decompress, FlushDecompress, Status};
use rayon::prelude::*;

#[derive(Default)]
pub(super) struct Batch(std::vec::IntoIter<(usize, Option<Vec<u8>>)>);

// Au plus 16 Mio de corps décompressés, indépendamment des tailles annoncées.
const COUNT: usize = 256;
const LIMIT: usize = 64 * 1024;

impl Batch {
    pub(super) fn take(&mut self, data: &[u8], start: usize) -> Option<Vec<u8>> {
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

// En release, intégrer le constructeur du décompresseur à la division récursive de Rayon
// réservait, avec miniz, 53 Kio par niveau sur x86-64, même avant de décompresser. Plusieurs
// lectures simultanées suffisaient à épuiser une pile de 1 Mio. Le temporaire
// ne doit exister qu'à la feuille, le temps de construire le décompresseur.
#[inline(never)]
fn decoder() -> Decompress {
    Decompress::new(true)
}

// Hors des lots de terrain, les fiches des personnages utilisent la même
// compression. Ne créer le lecteur qu'au premier besoin, puis le réutiliser.
// La lecture habituelle accepte aussi les tailles et sommes inexactes du jeu.
pub(super) fn unpack(reader: &mut Option<Decompress>, raw: &[u8], out: &mut Vec<u8>) -> Option<()> {
    inflate(reader.get_or_insert_with(decoder), raw, out).or_else(|| super::decompress(raw, out))
}

// Une seule tentative, sans agrandissement du tampon. Une taille douteuse,
// un flux court ou une somme fausse repassent par le lecteur habituel.
fn decode(z: &mut Decompress, raw: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    inflate(z, raw, &mut bytes)?;
    Some(bytes)
}

fn inflate(z: &mut Decompress, raw: &[u8], bytes: &mut Vec<u8>) -> Option<()> {
    let payload = raw.get(4..)?;
    let size = u32_at(raw, 0) as usize;
    if size == 0 || size >= LIMIT || payload.len() > LIMIT {
        return None;
    }
    bytes.clear();
    bytes.reserve(size + 1);
    z.reset(true);
    let status = z.decompress_vec(payload, bytes, FlushDecompress::Finish).ok()?;
    (status == Status::StreamEnd && bytes.len() == size).then_some(())
}

/// Fenêtre demandée sur la carte principale. Un rayon absent garde la carte entière.
pub struct TerrainRegion<'a> {
    pub worldspace: &'a str,
    pub center: (i32, i32),
    pub radius: Option<i32>,
}

/// L'étendue utile d'un monde accessible par une porte ou un script. La même
/// limite sert à la lecture, à la construction du sol et au montage de l'eau.
pub struct LandBounds {
    pub low: [i32; 2],
    pub high: [i32; 2],
}

impl Default for LandBounds {
    fn default() -> Self {
        Self { low: [i32::MAX; 2], high: [i32::MIN; 2] }
    }
}

impl LandBounds {
    pub fn include(&mut self, position: [f32; 3]) {
        // Garder trois cellules au-delà du dernier objet posé. Le Strip seul
        // déclare 4 096 cellules, dont 306 entrent dans cette marge avec les DLC.
        for (a, x) in position[..2].iter().enumerate() {
            let cell = (x / super::CELL_SIZE).floor() as i32;
            self.low[a] = self.low[a].min(cell.saturating_sub(3));
            self.high[a] = self.high[a].max(cell.saturating_add(3));
        }
    }

    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        (self.low[0]..=self.high[0]).contains(&x) && (self.low[1]..=self.high[1]).contains(&y)
    }
}

/// Les limites d'une carte dépendent des objets de tous les plugins. Attendre
/// leurs derniers remplacements en ne gardant qu'une vue sur le fichier mappé.
pub(super) struct Pending<'a> {
    pub world: u32,
    pub grid: (i32, i32),
    pub source: &'a super::load_order::Source<'a>,
    pub raw: &'a [u8],
    pub compressed: bool,
}

pub(super) fn land(worldspace: u32, grid: (i32, i32), body: &[u8]) -> Option<super::Land> {
    let (base_height, heights) = super::parse_land_heights(body)?;
    Some(super::Land {
        worldspace,
        grid,
        base_height,
        heights,
        base_textures: super::parse_land_base_textures(body),
        layers: super::parse_land_layers(body),
    })
}

pub(super) fn selected(mut pending: Vec<Pending<'_>>, region: TerrainRegion<'_>, out: &mut super::EsmContents) {
    let Some(main) = out.worldspace_by_editor_id(region.worldspace).map(|w| w.form_id) else { return };
    let mut bounds = std::collections::HashMap::<u32, LandBounds>::new();
    for r in out.references.iter().filter(|r| r.worldspace != main) {
        bounds.entry(r.worldspace).or_default().include(r.position);
    }
    pending.retain(|p| {
        if p.world != main {
            return bounds.get(&p.world).is_some_and(|b| b.contains(p.grid));
        }
        region.radius.is_none_or(|radius| {
            let r = radius.max(0) as u32;
            p.grid.0.abs_diff(region.center.0) <= r && p.grid.1.abs_diff(region.center.1) <= r
        })
    });
    // La collecte indexée garde l'ordre du fichier. Traduire les textures
    // avec la table du plugin d'origine, même une fois le suivant parcouru.
    let decoded: Vec<_> = pending
        .into_par_iter()
        .with_min_len(16)
        .map_init(|| (decoder(), Vec::new()), |(z, bytes), p| {
            if p.compressed {
                if inflate(z, p.raw, bytes).is_none() {
                    super::decompress(p.raw, bytes).ok_or(())?;
                }
            } else if p.source.is_global() {
                return Ok(land(p.world, p.grid, p.raw));
            } else {
                bytes.clear();
                bytes.extend_from_slice(p.raw);
            }
            if !p.source.is_global() {
                p.source.translate(b"LAND", bytes);
            }
            Ok(land(p.world, p.grid, bytes))
        })
        .collect();
    out.lands = decoded
        .into_iter()
        .filter_map(|result| match result {
            Ok(cell) => cell,
            Err(()) => {
                out.stats.decompression_failures += 1;
                None
            }
        })
        .collect();
}
