//! Les ronds dans l'eau : ce que laissent un marcheur, une balle ou une caisse qui tombe.
//!
//! Une grille de hauteurs suit le joueur et propage l'équation des ondes, au processeur : 65 536 cases
//! en quelques dizaines de microsecondes, et rien du tout tant que l'eau est calme. Elle vaut pour
//! toutes les nappes à la fois : deux eaux superposées partageraient leurs ronds, ce que la Mojave ne
//! montre nulle part.

use super::Renderer;
use super::effects::Effect;

/// Cases par côté, et leur taille : 2 048 unités de côté, trente mètres, au centimètre près de onze.
const SIDE: usize = 256;
const CASE: f32 = 8.0;
const STEP: f32 = 1.0 / 60.0;
/// Carré du nombre de Courant : des ondes à 120 unités par seconde. Stable jusqu'à un demi.
const PACE: f32 = 0.0625;
/// Ce qu'une onde garde à chaque pas : elle perd la moitié de sa hauteur en une seconde environ.
const KEPT: f32 = 0.988;
/// Une crête plus haute sortirait de ce que la surface plane sait montrer.
const HIGHEST: f32 = 12.0;
/// En dessous, plus rien ne se voit et la grille se rendort.
const CALM: f32 = 0.012;
/// Écart au centre, en cases, au-delà duquel la fenêtre rejoint le joueur.
const STRAY: i32 = 24;

struct Field {
    now: Vec<f32>,
    before: Vec<f32>,
    /// Case du monde sous le coin de la grille.
    corner: [i32; 2],
    awake: bool,
    owed: f32,
}

impl Field {
    fn new() -> Self {
        Self { now: vec![0.0; SIDE * SIDE], before: vec![0.0; SIDE * SIDE], corner: [0; 2], awake: false, owed: 0.0 }
    }

    /// Enfonce l'eau en `at` et la relève autour, sans en ajouter ni en ôter.
    fn stir(&mut self, at: [f32; 2], radius: f32, depth: f32) {
        let radius = (radius / CASE).max(1.2);
        let centre: [f32; 2] = std::array::from_fn(|a| at[a] / CASE - self.corner[a] as f32 - 0.5);
        let reach = radius * 2.6;
        // `!(…)` écarte aussi une position qui n'est pas un nombre.
        if !centre.iter().all(|&c| c > reach + 1.0 && c < SIDE as f32 - reach - 2.0) || !depth.is_finite() {
            return;
        }
        for y in (centre[1] - reach) as usize..=(centre[1] + reach) as usize {
            for x in (centre[0] - reach) as usize..=(centre[0] + reach) as usize {
                let u = ((x as f32 - centre[0]).powi(2) + (y as f32 - centre[1]).powi(2)) / (radius * radius);
                let push = depth * (1.0 - u) * (-u).exp();
                let cell = &mut self.now[y * SIDE + x];
                *cell = (*cell - push).clamp(-HIGHEST, HIGHEST);
            }
        }
        self.awake = true;
    }

    /// Recentre la fenêtre sur `eye`, en gardant les ondes à leur place dans le monde.
    fn follow(&mut self, eye: [f32; 2]) {
        let wanted: [i32; 2] = std::array::from_fn(|a| (eye[a] / CASE).floor() as i32 - SIDE as i32 / 2);
        let shift: [i32; 2] = std::array::from_fn(|a| wanted[a].saturating_sub(self.corner[a]));
        if shift.iter().all(|s| s.abs() <= STRAY) {
            return;
        }
        self.corner = wanted;
        if !self.awake {
            return;
        }
        for field in [&mut self.now, &mut self.before] {
            let old = std::mem::replace(field, vec![0.0; SIDE * SIDE]);
            let side = SIDE as i32;
            for y in 0..side {
                let from = y.saturating_add(shift[1]);
                let (first, last) = ((-shift[0].clamp(-side, side)).max(0), (side - shift[0].clamp(-side, side)).min(side));
                if (0..side).contains(&from) && first < last {
                    let row = (y * side) as usize;
                    let source = (from * side + first + shift[0]) as usize;
                    field[row + first as usize..row + last as usize].copy_from_slice(&old[source..source + (last - first) as usize]);
                }
            }
        }
    }

    /// Avance d'une durée réelle. Dit si l'image de la grille a changé.
    fn advance(&mut self, dt: f32) -> bool {
        if !self.awake {
            return false;
        }
        // Une longue image ne rattrape pas tout : quatre pas suffisent à 15 images par seconde.
        self.owed = (self.owed + dt).min(STEP * 4.0);
        let mut moved = false;
        while self.owed >= STEP {
            self.owed -= STEP;
            self.propagate();
            moved = true;
        }
        if moved && self.now.iter().chain(&self.before).all(|h| h.abs() < CALM) {
            self.now.fill(0.0);
            self.before.fill(0.0);
            (self.awake, self.owed) = (false, 0.0);
        }
        moved
    }

    fn propagate(&mut self) {
        // La nouvelle hauteur prend la place de l'avant-dernière. Le bord reste à zéro.
        for y in 1..SIDE - 1 {
            let row = y * SIDE;
            let (up, here, down) = (&self.now[row - SIDE..row], &self.now[row..row + SIDE], &self.now[row + SIDE..row + 2 * SIDE]);
            let next = &mut self.before[row..row + SIDE];
            for x in 1..SIDE - 1 {
                let around = here[x - 1] + here[x + 1] + up[x] + down[x] - 4.0 * here[x];
                next[x] = (here[x] + (here[x] - next[x]) * KEPT + around * PACE) * 0.998;
            }
        }
        std::mem::swap(&mut self.now, &mut self.before);
        // Les ondes s'éteignent avant le bord au lieu d'y rebondir.
        const SHORE: usize = 12;
        for y in 0..SIDE {
            for x in 0..SIDE {
                let edge = x.min(y).min(SIDE - 1 - x).min(SIDE - 1 - y);
                if edge < SHORE {
                    let kept = 0.75 + 0.25 * edge as f32 / SHORE as f32;
                    self.now[y * SIDE + x] *= kept;
                    self.before[y * SIDE + x] *= kept;
                } else if y >= SHORE && y < SIDE - SHORE && x == SHORE {
                    // Le milieu de la ligne n'a rien à amortir.
                    break;
                }
            }
            if (SHORE..SIDE - SHORE).contains(&y) {
                for x in SIDE - SHORE..SIDE {
                    let kept = 0.75 + 0.25 * (SIDE - 1 - x) as f32 / SHORE as f32;
                    self.now[y * SIDE + x] *= kept;
                    self.before[y * SIDE + x] *= kept;
                }
            }
        }
    }
}

/// Un flottant sur seize bits. Les valeurs trop petites pour lui deviennent zéro.
pub(super) fn half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = (bits >> 16 & 0x8000) as u16;
    let exponent = (bits >> 23 & 0xff) as i32 - 112;
    match exponent {
        ..=0 => sign,
        31.. => sign | 0x7bff,
        _ => sign | (exponent as u16) << 10 | (bits >> 13 & 0x3ff) as u16,
    }
}

pub(super) struct Ripples {
    texture: wgpu::Texture,
    field: Field,
    texels: Vec<u16>,
}

impl Ripples {
    pub(super) fn new(texture: wgpu::Texture) -> Self {
        Self { texture, field: Field::new(), texels: vec![0; SIDE * SIDE] }
    }

    pub(super) fn texture(device: &wgpu::Device) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Ronds dans l'eau"),
            size: wgpu::Extent3d { width: SIDE as u32, height: SIDE as u32, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    pub(super) fn advance(&mut self, queue: &wgpu::Queue, dt: f32, eye: [f32; 3]) {
        let corner = self.field.corner;
        self.field.follow([eye[0], eye[1]]);
        let slid = self.field.awake && corner != self.field.corner;
        if !self.field.advance(dt) && !slid {
            return;
        }
        for (texel, &height) in self.texels.iter_mut().zip(&self.field.now) {
            *texel = half(height);
        }
        queue.write_texture(
            self.texture.as_image_copy(),
            bytemuck::cast_slice(&self.texels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIDE as u32 * 2), rows_per_image: None },
            self.texture.size(),
        );
    }

    /// Coin de la fenêtre, inverse de son côté, et si elle a quelque chose à montrer.
    pub(super) fn uniform(&self) -> [f32; 4] {
        let [x, y] = self.field.corner.map(|c| c as f32 * CASE);
        [x, y, 1.0 / (SIDE as f32 * CASE), f32::from(self.field.awake)]
    }
}

impl Renderer {
    /// Remue l'eau en ce point. `depth` est le creux laissé, en unités.
    pub(super) fn stir(&mut self, at: [f32; 3], radius: f32, depth: f32) {
        self.ripples.field.stir([at[0], at[1]], radius, depth);
    }

    /// Un corps haut de `height` se déplace, les pieds en `feet`. Dit s'il vient de tomber à l'eau.
    pub fn wade(&mut self, feet: [f32; 3], height: f32, radius: f32, velocity: [f32; 3], dt: f32) -> bool {
        /// Vitesse de chute qui fait une gerbe, en unités par seconde : un saut d'un mètre.
        const PLUNGE: f32 = -300.0;
        /// Creux qu'une vitesse d'une unité par seconde laisse en une seconde.
        const FURROW: f32 = 0.1;
        if dt <= 0.0 {
            return false;
        }
        let Some(level) = self.water_height_at(feet[0], feet[1]) else { return false };
        if feet[2] >= level || feet[2] + height <= level {
            return false;
        }
        let surface = [feet[0], feet[1], level];
        if velocity[2] < PLUNGE && feet[2] - velocity[2] * dt >= level {
            self.emit_with_mark(Effect::Water, surface, [0.0, 0.0, 1.0], false);
            self.stir(surface, radius * 1.6, 10.0);
            return true;
        }
        let speed = velocity.iter().map(|v| v * v).sum::<f32>().sqrt().min(500.0);
        if speed > 8.0 {
            self.stir(surface, radius, speed * FURROW * dt.min(0.05));
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn centred() -> Field {
        let mut field = Field::new();
        field.follow([0.0, 0.0]);
        field
    }

    fn at(field: &Field, x: i32, y: i32) -> f32 {
        field.now[((y - field.corner[1]) * SIDE as i32 + x - field.corner[0]) as usize]
    }

    #[test]
    fn a_stone_makes_a_ring_that_travels_then_dies() {
        let mut field = centred();
        field.stir([0.0, 0.0], 16.0, 3.0);
        assert!(at(&field, 0, 0) < -2.0);
        let volume: f32 = field.now.iter().sum();
        assert!(volume.abs() < 0.5, "l'eau ne se crée pas : {volume}");
        assert!(at(&field, 24, 0).abs() < 1e-6);
        let mut reached = 0.0_f32;
        for _ in 0..180 {
            field.advance(STEP * 1.001);
            reached = reached.max(at(&field, 24, 0).abs());
            assert!(field.now.iter().all(|h| h.is_finite() && h.abs() <= HIGHEST));
        }
        assert!(reached > 0.02, "l'onde atteint deux mètres et demi : {reached}");
        for _ in 0..1200 {
            field.advance(STEP * 1.001);
        }
        assert!(!field.awake, "l'eau finit par se calmer");
    }

    #[test]
    fn the_window_follows_without_moving_the_waves() {
        let mut field = centred();
        field.stir([80.0, -40.0], 16.0, 3.0);
        let before = at(&field, 10, -5);
        field.follow([40.0 * CASE, -30.0 * CASE]);
        assert_eq!(at(&field, 10, -5), before);
        field.follow([-900_000.0, 0.0]);
        assert!(field.now.iter().all(|&h| h == 0.0), "un voyage n'emporte pas les vagues");
    }

    #[test]
    fn far_or_absurd_disturbances_are_ignored() {
        let mut field = centred();
        field.stir([1.0e6, 0.0], 16.0, 3.0);
        field.stir([f32::NAN, 0.0], 16.0, 3.0);
        field.stir([0.0, 0.0], 16.0, f32::NAN);
        assert!(!field.awake);
    }

    #[test]
    fn sixteen_bits_keep_the_heights() {
        assert_eq!([half(0.0), half(1.0), half(-2.0), half(0.5), half(1e-9)], [0, 0x3c00, 0xc000, 0x3800, 0]);
    }
}
