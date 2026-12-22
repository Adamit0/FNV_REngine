//! Eau du plugin. Les références restent des FormID jusqu'au montage, car CELL
//! et WRLD peuvent précéder WATR. Format vérifié dans wbDefinitionsFNV de xEdit.
use super::{Land, WaterCell, f32_at, string_subrecord, subrecord, u32_at, u32_subrecord};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default)]
pub struct Water {
    pub types: HashMap<u32, Profile>,
    pub worlds: HashMap<u32, Source>,
    pub interiors: HashMap<u32, (f32, Source)>,
    pub placed: HashMap<u32, Placeable>,
    /// Le niveau d'eau de chaque monde (`WRLD.DNAM`, second flottant).
    levels: HashMap<u32, f32>,
    /// Les cellules en eau qui ne donnent pas leur cote : elles prennent celle de leur monde.
    unlevelled: Vec<(u32, (i32, i32), Source)>,
}

impl Water {
    pub(super) fn world(&mut self, world: u32, body: &[u8]) {
        self.worlds.insert(world, Source::read(body, b"NAM2"));
        if let Some(level) = subrecord(body, b"DNAM").filter(|d| d.len() >= 8).map(|d| f32_at(d, 4)) {
            self.levels.insert(world, level);
        }
    }

    pub(super) fn unlevelled(&mut self, world: u32, grid: (i32, i32), source: Source) {
        self.unlevelled.push((world, grid, source));
    }

    /// Met au niveau de leur monde les cellules en eau qui n'ont pas de cote.
    ///
    /// Presque toutes les cellules se disent en eau : 20 397 dans la Mojave, dont 434 seulement
    /// donnent une cote. Les autres sont à celle du monde, que leur relief dépasse le plus
    /// souvent. On ne garde donc que celles dont un point du sol passe dessous : la rivière Virgin
    /// de Zion (124 cellules à 5 000), le bas du Colorado (421 à −2 300), Dry Wells (25 à 550).
    ///
    /// La cellule des objets persistants d'un monde se dit aussi en (0, 0), par-dessus la vraie :
    /// une nappe par case suffit.
    pub(super) fn settle(&mut self, lands: &[Land], waters: &mut Vec<WaterCell>) {
        let lowest: HashMap<_, f32> = lands
            .iter()
            .filter(|land| self.levels.contains_key(&land.worldspace))
            .map(|land| ((land.worldspace, land.grid), lowest_point(land)))
            .collect();
        let mut wet: HashSet<_> = waters.iter().map(|w| (w.worldspace, w.grid)).collect();
        for (worldspace, grid, source) in std::mem::take(&mut self.unlevelled) {
            let Some(&height) = self.levels.get(&worldspace) else { continue };
            let floods = lowest.get(&(worldspace, grid)).is_some_and(|&ground| ground < height);
            if floods && wet.insert((worldspace, grid)) {
                waters.push(WaterCell { source, worldspace, grid, height });
            }
        }
    }
}

/// Le point le plus bas d'une cellule, en unités du jeu. `VHGT` code des écarts : le premier d'une
/// ligne part du début de la précédente, les autres du point à leur gauche.
fn lowest_point(land: &Land) -> f32 {
    let (mut row_start, mut lowest) = (land.base_height, f32::MAX);
    for row in land.heights.chunks_exact(33) {
        row_start += f32::from(row[0]);
        let mut height = row_start;
        lowest = lowest.min(height);
        for &delta in &row[1..] {
            height += f32::from(delta);
            lowest = lowest.min(height);
        }
    }
    lowest * 8.0
}

#[derive(Debug, Default)]
pub struct Source {
    pub kind: u32,
    pub noise: String,
}

impl Source {
    pub(super) fn read(body: &[u8], tag: &[u8; 4]) -> Self {
        Self {
            kind: u32_subrecord(body, tag).unwrap_or_default(),
            noise: string_subrecord(body, b"XNAM").unwrap_or_default(),
        }
    }
}

#[derive(Debug)]
pub struct Placeable {
    pub model: String,
    pub kind: u32,
    pub flags: u32,
}

impl Placeable {
    pub(super) fn read(body: &[u8]) -> Option<Self> {
        let d = subrecord(body, b"DNAM")?;
        if d.len() < 8 {
            return None;
        }
        Some(Self {
            model: string_subrecord(body, b"MODL")?,
            flags: u32_at(d, 0),
            kind: u32_at(d, 4),
        })
    }
}

#[derive(Debug)]
pub struct Profile {
    pub noise: String,
    pub opacity: u8,
    pub reflective: bool,
    pub shallow: [u8; 3],
    pub deep: [u8; 3],
    pub reflection: [u8; 3],
    pub sun_power: f32,
    pub reflectivity: f32,
    pub fresnel: f32,
    pub fog: [f32; 3],
    pub submerged: [f32; 3],
    pub distortion: f32,
    pub noise_scale: f32,
    pub drift: [f32; 2],
    pub amplitude: f32,
}

impl Default for Profile {
    fn default() -> Self {
        Self::read(&[])
    }
}

impl Profile {
    pub(super) fn read(body: &[u8]) -> Self {
        // L'ancien DATA de 186 octets partage les 184 premiers octets de DNAM.
        // Ses deux derniers octets codent les dégâts, jamais une amplitude.
        let d = subrecord(body, b"DNAM")
            .or_else(|| {
                subrecord(body, b"DATA")
                    .filter(|d| d.len() == 186)
                    .map(|d| &d[..184])
            })
            .unwrap_or_default();
        let number = |offset: usize, default: f32| {
            d.get(offset..offset + 4)
                .map(|v| f32_at(v, 0))
                .filter(|n| n.is_finite())
                .unwrap_or(default)
        };
        let rgb = |offset: usize, default: [u8; 3]| {
            d.get(offset..offset + 3)
                .map_or(default, |c| [c[0], c[1], c[2]])
        };
        let byte = |tag: &[u8; 4], default: u8| {
            subrecord(body, tag)
                .and_then(|v| v.first())
                .copied()
                .unwrap_or(default)
        };
        let (s, c) = number(100, 180.).to_radians().sin_cos();
        let speed = number(112, 0.06).clamp(-1., 1.);
        Self {
            noise: string_subrecord(body, b"NNAM").unwrap_or_default(),
            opacity: byte(b"ANAM", 50),
            reflective: byte(b"FNAM", 2) & 2 != 0,
            sun_power: number(16, 400.).clamp(16., 2000.),
            reflectivity: number(20, 0.6).clamp(0., 1.),
            fresnel: number(24, 0.75).clamp(0., 1.),
            shallow: rgb(40, [52, 75, 66]),
            deep: rgb(44, [22, 41, 34]),
            reflection: rgb(48, [21, 32, 23]),
            fog: [number(32, 0.), number(36, 750.), number(132, 1.)],
            submerged: [number(144, 0.), number(148, 1300.), number(140, 1.)],
            distortion: number(152, 600.).clamp(0., 1500.),
            noise_scale: number(136, 1000.).clamp(64., 8192.),
            drift: [c * speed, s * speed],
            amplitude: (number(96, 14.).clamp(0., 50.) / 14.)
                * (number(184, 0.3) + number(188, 0.53) + number(192, 0.17)).clamp(0., 2.),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field(body: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
        body.extend(name);
        body.extend((data.len() as u16).to_le_bytes());
        body.extend(data);
    }
    #[test]
    fn legacy_damage_is_not_wave_amplitude() {
        let mut d = [0; 186];
        d[40..43].copy_from_slice(&[21, 22, 23]);
        d[96..100].copy_from_slice(&14f32.to_le_bytes());
        d[184..].fill(255);
        let mut b = vec![];
        field(&mut b, b"DATA", &d);
        field(&mut b, b"ANAM", &[87]);
        let p = Profile::read(&b);
        assert_eq!((p.shallow, p.opacity), ([21, 22, 23], 87));
        assert!((p.amplitude - 1.).abs() < 0.001);
    }
    #[test]
    fn a_cell_without_a_level_takes_its_worlds_where_the_ground_dips_under() {
        let land = |grid, base_height, dip| {
            let mut heights = vec![0; 33 * 33];
            heights[40] = dip;
            Land { worldspace: 1, grid, base_height, heights, base_textures: [None; 4], layers: vec![] }
        };
        let mut world = vec![];
        field(&mut world, b"DNAM", &[0f32.to_le_bytes(), 800f32.to_le_bytes()].concat());
        let mut water = Water::default();
        water.world(1, &world);
        for (world, grid) in [(1, (0, 0)), (1, (1, 0)), (1, (1, 0)), (1, (2, 0)), (2, (0, 0))] {
            water.unlevelled(world, grid, Source::default());
        }
        // 101 et 101 − 2, à huit unités le cran : seule la seconde passe sous 800.
        let mut found = vec![];
        water.settle(&[land((0, 0), 101., 0), land((1, 0), 101., -2)], &mut found);
        assert_eq!(found.iter().map(|w| (w.worldspace, w.grid, w.height)).collect::<Vec<_>>(), [(1, (1, 0), 800.)]);
    }
    #[test]
    fn invalid_visual_data_is_bounded() {
        let mut b = vec![];
        field(&mut b, b"DNAM", &[255; 41]);
        let p = Profile::read(&b);
        assert_eq!(p.shallow, Profile::default().shallow);
        assert!(p.sun_power.is_finite());
        assert!(Placeable::read(&[]).is_none());
    }
}
