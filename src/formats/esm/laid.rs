//! Les corps que le plugin pose déjà tombés (`XRGD`).
//!
//! 278 personnages et 109 créatures de `FalloutNV.esm` portent la pose exacte de leur cadavre : le
//! concepteur a laissé tomber la poupée dans l'éditeur, et l'a enregistrée. 28 octets par corps du
//! squelette, dans l'ordre de ses objets de collision : le numéro de la partie, trois octets de
//! remplissage, la place et les trois angles d'Euler — les mêmes que ceux d'une référence, dans le
//! même ordre — relatifs à l'os du dessus. Le premier, le bassin, a une place nulle : il est à la
//! position de la référence, et tourne avec elle. C'est le plugin qui le dit : le même cadavre de mante
//! copié en deux endroits (0FE0C0 et 0FE0C1) garde ses angles au bit près sous deux caps différents.

use super::{Reference, f32_at, subrecord};

/// La place et les trois angles d'un corps, dans le repère de l'os du dessus.
pub type Placed = ([f32; 3], [f32; 3]);

#[derive(Debug, Clone, PartialEq)]
pub struct Laid {
    /// Où est posée la référence, et comment elle est tournée.
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub limbs: Vec<Placed>,
}

const LIMB: usize = 28;

impl Laid {
    pub(super) fn parse(body: &[u8], reference: &Reference) -> Option<Laid> {
        let data = subrecord(body, b"XRGD")?;
        let vector = |at: usize| -> [f32; 3] { std::array::from_fn(|a| f32_at(data, at + a * 4)) };
        let limbs: Vec<Placed> = (0..data.len() / LIMB).map(|i| (vector(i * LIMB + 4), vector(i * LIMB + 16))).collect();
        let sound = !limbs.is_empty() && limbs.iter().all(|(at, turn)| at.iter().chain(turn).all(|v| v.is_finite()));
        sound.then_some(Laid { position: reference.position, rotation: reference.rotation, limbs })
    }
}
