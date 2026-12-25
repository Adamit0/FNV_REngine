//! Les accessoires : ce que les scripts font paraître et disparaître.
//!
//! Un campement qui se dresse, une barricade qui tombe, un cadavre qu'on découvre : le jeu pose
//! d'avance les deux états d'un lieu et bascule de l'un à l'autre. Ses scripts commandent ainsi
//! 940 références, qui en entraînent 2 200 autres. Toutes sont donc montées dès le départ, chacune
//! avec un numéro de corps — le moyen qu'a déjà le renderer de déplacer une instance parmi ses
//! jumelles —, et celles qui sont en coulisse n'y sont qu'un point : ni image, ni ombre, ni obstacle.

use std::collections::HashMap;

use super::fixtures::Fixtures;
use super::{collapsed, shaders, Renderer};
use crate::formats::nif::NifSubMesh;
use crate::game::collision::CollisionWorld;
use crate::game::physics::PhysicsWorld;

/// Le numéro d'une instance que rien ne déplace, dans un lot où d'autres le sont.
pub(super) const FIXED: u32 = u32::MAX;

/// Les références mobiles de chaque modèle : leur rang parmi ses poses, et leur FormID.
pub(super) type Slots = HashMap<String, Vec<(usize, u32)>>;

/// Position, rotation et échelle d'une référence, comme le plugin les donne.
type Placement = ([f32; 3], [f32; 3], f32);

enum Means {
    /// Un morceau de décor, ses corps solides avec lui.
    Still {
        handle: u32,
        model: [[f32; 4]; 4],
        sphere: ([f32; 3], f32),
        solid: Option<u32>,
        /// Sa pose, et le milieu de son modèle, pour le poser ailleurs.
        placement: Placement,
        centre: [f32; 3],
    },
    /// Un objet que la physique fait rouler.
    Loose(u32),
    /// Une porte, un coffre : voir [`Fixtures`].
    Fixture,
}

struct Prop {
    means: Means,
    shown: bool,
}

/// Ce que porte un lieu, et qu'un accessoire touche en changeant d'état.
pub struct Set<'a> {
    pub renderer: &'a mut Renderer,
    pub collision: &'a mut CollisionWorld,
    pub fixtures: &'a mut Fixtures,
    pub physics: &'a mut PhysicsWorld,
}

/// Tous les accessoires d'un lieu.
#[derive(Default)]
pub struct Props {
    by_form: HashMap<u32, Prop>,
}

impl Props {
    fn insert(&mut self, form: u32, means: Means) {
        self.by_form.insert(form, Prop { means, shown: true });
    }

    pub(super) fn loose(&mut self, form: u32, body: u32) {
        self.insert(form, Means::Loose(body));
    }

    pub(super) fn fixture(&mut self, form: u32) {
        self.insert(form, Means::Fixture);
    }

    /// Inscrit les références mobiles d'un modèle, et rend le numéro de chacune de ses poses.
    /// `solids` sont ses corps solides, dans le même ordre, ou rien s'il se traverse.
    pub(super) fn still(
        &mut self,
        renderer: &mut Renderer,
        slots: &[(usize, u32)],
        placements: &[Placement],
        submeshes: &[NifSubMesh],
        solids: Option<&Vec<u32>>,
    ) -> Vec<u32> {
        let mut handles = vec![FIXED; placements.len()];
        let (centre, radius) = extent(submeshes);
        let first = renderer.claim_bodies(slots.len() as u32);
        for (handle, &(slot, form)) in (first..).zip(slots) {
            let (position, rotation, scale) = placements[slot];
            let model = shaders::create_instance_raw(position, rotation, scale, 0.0, 0).model_matrix;
            let sphere = (super::world::transform_point(&model, centre), radius * scale.abs().max(1e-3));
            handles[slot] = handle;
            let solid = solids.and_then(|solids| solids.get(slot)).copied();
            self.insert(form, Means::Still { handle, model, sphere, solid, placement: placements[slot], centre });
        }
        handles
    }

    /// Pose ailleurs un morceau du décor, son corps solide avec lui : un champ de force qu'on écarte, une
    /// caisse qu'on descend. Rend `false` si la référence n'en est pas un.
    pub fn put(&mut self, form: u32, at: [f32; 3], yaw: f32, set: &mut Set) -> bool {
        let Some(prop) = self.by_form.get_mut(&form) else { return false };
        let Means::Still { handle, model, sphere, solid, placement, centre } = &mut prop.means else { return false };
        let (rotation, scale) = ([placement.1[0], placement.1[1], yaw], placement.2);
        *placement = (at, rotation, scale);
        *model = shaders::create_instance_raw(at, rotation, scale, 0.0, 0).model_matrix;
        sphere.0 = super::world::transform_point(model, *centre);
        if let Some(solid) = *solid {
            set.collision.shift(solid, at, shaders::placement_rotation(rotation));
        }
        if prop.shown {
            set.renderer.move_body(*handle, *model, *sphere);
        }
        true
    }

    pub fn len(&self) -> usize {
        self.by_form.len()
    }

    /// Met les accessoires d'un lieu dans l'état que dit `present` : tous, ou le seul `only`.
    pub fn settle(&mut self, only: Option<u32>, present: &dyn Fn(u32) -> bool, set: &mut Set) {
        match only {
            Some(form) => {
                if let Some(prop) = self.by_form.get_mut(&form) {
                    prop.show(form, present(form), set);
                }
            }
            None => {
                for (&form, prop) in &mut self.by_form {
                    prop.show(form, present(form), set);
                }
            }
        }
    }
}

impl Prop {
    fn show(&mut self, form: u32, visible: bool, set: &mut Set) {
        if self.shown == visible {
            return;
        }
        self.shown = visible;
        match self.means {
            Means::Still { handle, model, sphere, solid, .. } => {
                match visible {
                    true => set.renderer.move_body(handle, model, sphere),
                    false => vanish(set.renderer, handle, model[3]),
                }
                if let Some(solid) = solid {
                    set.collision.set_present(solid, visible);
                }
            }
            Means::Loose(body) => {
                let physics = &mut *set.physics;
                physics.set_present(body, visible);
                let (model, handle) = (physics.model_matrix(body), physics.handle(body));
                match visible {
                    true => set.renderer.move_body(handle, model, physics.bounding_sphere(body)),
                    false => vanish(set.renderer, handle, model[3]),
                }
            }
            Means::Fixture => set.fixtures.set_present(form, visible, set.renderer, set.collision),
        }
    }
}

/// Réduit un corps à un point.
pub(super) fn vanish(renderer: &mut Renderer, body: u32, at: [f32; 4]) {
    renderer.move_body(body, collapsed(at), ([at[0], at[1], at[2]], 0.0));
}

/// Centre et rayon d'un modèle entier, dans son repère.
fn extent(submeshes: &[NifSubMesh]) -> ([f32; 3], f32) {
    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in submeshes.iter().flat_map(|s| &s.positions) {
        for a in 0..3 {
            min[a] = min[a].min(p[a]);
            max[a] = max[a].max(p[a]);
        }
    }
    if min[0] > max[0] {
        return ([0.0; 3], 1.0);
    }
    let half: [f32; 3] = std::array::from_fn(|a| (max[a] - min[a]) * 0.5);
    (std::array::from_fn(|a| min[a] + half[a]), (half[0] * half[0] + half[1] * half[1] + half[2] * half[2]).sqrt())
}
