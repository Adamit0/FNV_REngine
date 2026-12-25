//! Cartes du Pip-Boy. Les dimensions de l'image et ses bornes en cellules sont deux
//! renseignements distincts du WRLD. Chaque lieu est lui-même une référence posée (XMRK).

use super::{
    CELL_SIZE, INITIALLY_DISABLED, f32_at, f32_subrecord, i32_at, string_subrecord, subrecord, u16_at, u32_subrecord,
};

#[derive(Debug, Clone)]
pub struct WorldMap {
    pub image: String,
    pub size: [f32; 2],
    northwest: [f32; 2],
    southeast: [f32; 2],
}

impl WorldMap {
    /// Le nord est en haut. Certains lieux débordent du fond de carte : garder leur position
    /// relative au lieu de les empiler sur son bord. Le cadre du XML assure le découpage.
    pub fn project(&self, [x, y]: [f32; 2]) -> Option<[f32; 2]> {
        let u = (x - self.northwest[0]) / (self.southeast[0] - self.northwest[0]);
        let v = (y - self.northwest[1]) / (self.southeast[1] - self.northwest[1]);
        (u.is_finite() && v.is_finite()).then_some([u, v])
    }
}

pub(super) fn world_map(body: &[u8]) -> Option<WorldMap> {
    let image = string_subrecord(body, b"ICON").filter(|s| !s.is_empty())?;
    let d = subrecord(body, b"MNAM").filter(|d| d.len() >= 16)?;
    let size = [i32_at(d, 0) as f32, i32_at(d, 4) as f32];
    let cell = |i| (u16_at(d, i) as i16) as f32 * CELL_SIZE;
    let northwest = [cell(8), cell(10)];
    let southeast = [cell(12), cell(14)];
    if size.iter().any(|v| *v <= 0.0) || northwest[0] >= southeast[0] || northwest[1] <= southeast[1] {
        return None;
    }
    Some(WorldMap { image, size, northwest, southeast })
}

#[derive(Debug, Clone, Copy)]
pub struct Marker {
    pub form: u32,
    pub world: u32,
    pub position: [f32; 2],
    pub radius: Option<f32>,
    pub visible: bool,
    pub disabled: bool,
    /// On peut y voyager sans y être allé.
    pub open: bool,
    /// Le genre du lieu (`TNAM`), de 1 (une ville) à 14 (un abri) : son icône sur la carte.
    pub kind: u8,
    /// Où l'on arrive : 182 des 189 lieux de la Mojave désignent un repère, parfois loin de leur centre.
    pub arrival: u32,
    pub height: f32,
}

pub(super) fn marker(body: &[u8], form: u32, world: u32, flags: u32) -> Option<Marker> {
    let d = subrecord(body, b"DATA").filter(|d| d.len() >= 12)?;
    let position = [f32_at(d, 0), f32_at(d, 4)];
    if !position.iter().all(|v| v.is_finite()) {
        return None;
    }
    let flags_shown = subrecord(body, b"FNAM").and_then(|b| b.first()).copied().unwrap_or(0);
    Some(Marker {
        form,
        world,
        position,
        radius: f32_subrecord(body, b"XRDS").filter(|r| r.is_finite() && *r >= 0.0),
        visible: flags_shown & 1 != 0,
        disabled: flags & INITIALLY_DISABLED != 0,
        open: flags_shown & 2 != 0,
        kind: subrecord(body, b"TNAM").and_then(|b| b.first()).copied().unwrap_or(0),
        arrival: u32_subrecord(body, b"XLKR").unwrap_or(0),
        height: f32_at(d, 8),
    })
}
