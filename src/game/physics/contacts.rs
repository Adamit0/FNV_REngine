//! Contacts entre deux boîtes orientées. La normale va du second corps au premier,
//! comme celle du décor va du mur vers le corps qui le touche.

use super::*;

// Laisser une marge de quelques arrondis aux coordonnées de la Mojave (~100 000).
const GAP: f32 = 0.04;

impl Solid {
    fn axis(&self, i: usize) -> [f32; 3] {
        [
            self.rotation[0][i],
            self.rotation[1][i],
            self.rotation[2][i],
        ]
    }

    /// Demi-largeur de la projection de la boîte sur un axe unitaire.
    pub(super) fn extent(&self, n: [f32; 3]) -> f32 {
        (0..3)
            .map(|i| dot(n, self.axis(i)).abs() * self.half[i])
            .sum()
    }

    pub(super) fn near(&self, other: &Self) -> bool {
        let reach = self.radius + other.radius + GAP;
        distance2(self.position, other.position) <= reach * reach
    }

    pub(super) fn lever(&self, point: [f32; 3]) -> [f32; 3] {
        let offset = sub(point, self.position);
        let local =
            std::array::from_fn(|i| dot(self.axis(i), offset).clamp(-self.half[i], self.half[i]));
        rotate(&self.rotation, local)
    }

    /// Point de la face exposée le plus proche du milieu du contact. Entre deux faces
    /// parallèles, choisir systématiquement un coin ferait pivoter une pile centrée.
    fn face(&self, dir: [f32; 3], middle: [f32; 3]) -> [f32; 3] {
        let mut point = self.position;
        for i in 0..3 {
            let axis = self.axis(i);
            let projection = dot(dir, axis);
            let h = self.half[i];
            let offset = if projection.abs() < 0.01 {
                dot(sub(middle, self.position), axis).clamp(-h, h)
            } else {
                h.copysign(projection)
            };
            point = add(point, scaled(axis, offset));
        }
        point
    }

    /// Théorème des axes séparateurs : les six normales de faces et les neuf
    /// perpendiculaires à une paire d'arêtes. Deux sphères qui se coupent ne
    /// suffisent pas : une assiette réveillerait aussi celles de la pile voisine.
    fn overlap(&self, other: &Self) -> Option<([f32; 3], f32)> {
        let delta = sub(self.position, other.position);
        let mut best = ([0.0; 3], f32::INFINITY);
        let mut check = |axis| {
            let d = dot(delta, axis);
            let depth = self.extent(axis) + other.extent(axis) - d.abs();
            if depth < -GAP {
                return None;
            }
            if depth < best.1 {
                best = (scaled(axis, 1.0_f32.copysign(d)), depth);
            }
            Some(())
        };
        for i in 0..3 {
            check(self.axis(i))?;
            check(other.axis(i))?;
        }
        for i in 0..3 {
            for j in 0..3 {
                let axis = cross(self.axis(i), other.axis(j));
                if dot(axis, axis) > 1e-8 {
                    check(normalise(axis))?;
                }
            }
        }
        Some(best)
    }

    pub(super) fn rests_on(&self, under: &Self) -> bool {
        self.position[2] > under.position[2]
            && self.near(under)
            && self.overlap(under).is_some_and(|(n, _)| n[2] > 0.5)
    }

    fn at(&self, lever: [f32; 3]) -> [f32; 3] {
        add(self.velocity, cross(self.spin, lever))
    }

    fn resistance(&self, lever: [f32; 3], axis: [f32; 3]) -> f32 {
        if !self.awake {
            return 0.0;
        }
        let arm = cross(lever, axis);
        self.inverse_mass + dot(arm, apply_inertia(self, arm))
    }
}

/// Même point et deux impulsions opposées. Pour le décor, la seconde masse est infinie.
pub(super) fn respond(a: &mut Solid, mut b: Option<&mut Solid>, point: [f32; 3], n: [f32; 3]) {
    let ra = sub(point, a.position);
    let rb = b.as_ref().map_or([0.0; 3], |b| sub(point, b.position));
    let relative = |a: &Solid, b: Option<&Solid>| sub(a.at(ra), b.map_or([0.0; 3], |b| b.at(rb)));
    let speed = -dot(relative(a, b.as_deref()), n);
    if speed <= 0.0 {
        return;
    }
    // La pesanteur d'un seul sous-pas ne suffit pas à réveiller un appui stable.
    if speed > SLEEP_SPEED {
        a.awake = true;
        if let Some(b) = &mut b {
            b.awake = true;
        }
    }
    let bounce = if speed > RESTITUTION_FLOOR {
        b.as_ref()
            .map_or(a.restitution, |b| a.restitution.min(b.restitution))
    } else {
        0.0
    };
    let friction = b
        .as_ref()
        .map_or(a.friction, |b| (a.friction * b.friction).sqrt());
    let apply = |a: &mut Solid, b: Option<&mut Solid>, axis, delta: f32, limit: f32| {
        let cost = a.resistance(ra, axis) + b.as_ref().map_or(0.0, |b| b.resistance(rb, axis));
        if cost <= 1e-9 {
            return 0.0;
        }
        let magnitude = (delta / cost).min(limit);
        if a.awake {
            push(a, ra, scaled(axis, magnitude));
        }
        if let Some(b) = b
            && b.awake
        {
            push(b, rb, scaled(axis, -magnitude));
        }
        magnitude
    };
    let impulse = apply(
        a,
        b.as_deref_mut(),
        n,
        (1.0 + bounce) * speed,
        f32::INFINITY,
    );
    let v = relative(a, b.as_deref());
    let slip = sub(scaled(n, dot(v, n)), v);
    let speed = dot(slip, slip).sqrt();
    if speed > 1e-3 {
        apply(a, b, scaled(slip, 1.0 / speed), speed, friction * impulse);
    }
}

pub(super) fn solve(a: &mut Solid, b: &mut Solid) {
    let Some((n, depth)) = a.overlap(b) else {
        return;
    };
    a.supported |= n[2] > 0.5;
    b.supported |= n[2] < -0.5;
    let middle = scaled(add(a.position, b.position), 0.5);
    let point = scaled(add(a.face(scaled(n, -1.0), middle), b.face(n, middle)), 0.5);
    respond(a, Some(b), point, n);
    let wa = if a.awake { a.inverse_mass } else { 0.0 };
    let wb = if b.awake { b.inverse_mass } else { 0.0 };
    if depth > 0.0 && wa + wb > 0.0 {
        let correction = scaled(n, CORRECTION * depth / (wa + wb));
        a.position = add(a.position, scaled(correction, wa));
        b.position = sub(b.position, scaled(correction, wb));
    }
}
