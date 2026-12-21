//! Eau du plugin. Les références restent des FormID jusqu'au montage, car CELL
//! et WRLD peuvent précéder WATR. Format vérifié dans wbDefinitionsFNV de xEdit.
use super::{f32_at, string_subrecord, subrecord, u32_at, u32_subrecord};
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct Water {
    pub types: HashMap<u32, Profile>,
    pub worlds: HashMap<u32, Source>,
    pub interiors: HashMap<u32, (f32, Source)>,
    pub placed: HashMap<u32, Placeable>,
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
    fn invalid_visual_data_is_bounded() {
        let mut b = vec![];
        field(&mut b, b"DNAM", &[255; 41]);
        let p = Profile::read(&b);
        assert_eq!(p.shallow, Profile::default().shallow);
        assert!(p.sun_power.is_finite());
        assert!(Placeable::read(&[]).is_none());
    }
}
