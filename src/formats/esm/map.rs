//! Cartes du Pip-Boy. Les dimensions de l'image et ses bornes en cellules sont deux
//! renseignements distincts du WRLD. Chaque lieu est lui-même une référence posée (XMRK).

use super::{
    CELL_SIZE, INITIALLY_DISABLED, f32_at, f32_subrecord, i32_at, string_subrecord, subrecord, u16_at,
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
}

pub(super) fn marker(body: &[u8], form: u32, world: u32, flags: u32) -> Option<Marker> {
    let d = subrecord(body, b"DATA").filter(|d| d.len() >= 12)?;
    let position = [f32_at(d, 0), f32_at(d, 4)];
    if !position.iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(Marker {
        form,
        world,
        position,
        radius: f32_subrecord(body, b"XRDS").filter(|r| r.is_finite() && *r >= 0.0),
        visible: subrecord(body, b"FNAM").and_then(|b| b.first()).is_some_and(|f| f & 1 != 0),
        disabled: flags & INITIALLY_DISABLED != 0,
    })
}
