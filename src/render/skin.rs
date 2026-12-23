//! Paramètres visuels indépendants des textures FaceGen. La santé est un indice
//! de perfusion, pas une mesure de sang. Aucune valeur de jeu n'est modifiée.
use super::shaders::InstanceRaw;

pub(super) const SKIN: u32 = 1 << 7;
pub(super) const FACE: u32 = 1 << 8;
// Bits 0..8 réservés aux matériaux. Les valeurs neutres ont les bits à zéro,
// y compris pour un personnage sans simulation (aperçu, modèle isolé).
const FLAGS: u32 = (1 << 9) - 1;

#[derive(Clone, Copy, Default)]
pub(crate) struct Complexion {
    pub health: f32,
    loss: f32,
    effort: f32,
    initialized: bool,
    packed: u32,
}

fn unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0., 1.) } else { 0. }
}

impl Complexion {
    pub fn healthy() -> Self {
        Self {
            health: 1.,
            ..Self::default()
        }
    }

    /// Une réponse exponentielle reste la même à 30 ou 144 images/seconde.
    /// Les morts déjà présents au chargement apparaissent immédiatement pâles.
    pub fn update(&mut self, dt: f32, speed: f32, dead: bool, dry: f32, rads: f32) -> bool {
        let t = if dt.is_finite() { dt.max(0.) } else { 0. };
        let damage = if self.health.is_finite() {
            unit(1. - self.health)
        } else {
            0.
        };
        let target = if dead { 1. } else { 0.78 * damage * damage };
        let tau = if dead {
            3.5
        } else if target > self.loss {
            0.85
        } else {
            2.5
        };
        if !self.initialized {
            self.loss = target;
            self.initialized = true;
        }
        self.loss += (target - self.loss) * (1. - (-t / tau).exp());
        let running = if dead { 0. } else { unit((speed - 50.) / 225.) };
        let recovery = if running > self.effort { 1.8 } else { 5. };
        self.effort += (running - self.effort) * (1. - (-t / recovery).exp());
        let byte = |v, max: f32| (unit(v) * max).round() as u32;
        let old = self.packed;
        self.packed = (byte(self.loss, 255.) << 9)
            | (byte(self.effort * (1. - self.loss), 127.) << 17)
            | (byte(dry, 15.) << 24)
            | (byte(rads, 15.) << 28);
        self.packed != old
    }

    pub fn apply(self, instance: &mut InstanceRaw) {
        if instance.flags & SKIN != 0 {
            instance.flags = (instance.flags & FLAGS) | self.packed;
        }
    }
}

// Intégration de l'éclairage autour d'une surface courbe. Pour chaque angle
// d'incidence et courbure, convoluer le cosinus éclairé avec trois gaussiennes.
// Le rouge diffuse plus loin que le vert et le bleu. Profil artistique en RGB,
// tabulé une seule fois au démarrage (128 × 32 × 4 octets).
const WIDTH: u32 = 128;
const HEIGHT: u32 = 32;

fn profile() -> Vec<u8> {
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        let curve = y as f32 / (HEIGHT - 1) as f32;
        for x in 0..WIDTH {
            let angle = (2. * x as f32 / (WIDTH - 1) as f32 - 1.).acos();
            for sigma in [0.54, 0.30, 0.19] {
                let mut sum = 0.;
                let mut norm = 0.;
                for i in -12..=12 {
                    let radius = i as f32 * 0.25;
                    let weight = (-0.5 * radius * radius).exp();
                    sum += (angle + radius * sigma * curve).cos().max(0.) * weight;
                    norm += weight;
                }
                pixels.push((255. * sum / norm).round() as u8);
            }
            pixels.push(255);
        }
    }
    pixels
}

pub(super) fn lookup(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: WIDTH,
        height: HEIGHT,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Diffusion cutanée"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        &profile(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(WIDTH * 4),
            rows_per_image: None,
        },
        size,
    );
    texture.create_view(&Default::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::nif::{BlendMode, NifMaterial};
    use crate::render::world::material_flags;

    /// La fumée a pris un jour le bit de la peau : tous les visages étaient éclairés comme un
    /// volume sans normale, et rien ne le signalait.
    #[test]
    fn skin_is_never_shaded_as_smoke() {
        use crate::render::shaders::{model_shader, MATERIAL_PARTICLE};
        assert_eq!(MATERIAL_PARTICLE & (SKIN | FACE), 0);
        // Une peau blessée se sert des bits 9 à 31 : le shader écarte donc la peau avant de lire
        // celui des particules.
        let shader = model_shader();
        assert!(shader.contains(&format!("const FLAG_PARTICLE: u32 = {MATERIAL_PARTICLE}u;")));
        assert!(shader.contains(&format!("const FLAG_SKIN: u32 = {SKIN}u;")));
        assert!(shader.contains("(FLAG_PARTICLE | FLAG_SKIN)) == FLAG_PARTICLE"));
    }

    #[test]
    fn only_opaque_skin_can_mark_scene_alpha() {
        let mut mat = NifMaterial {
            tint: Some([118, 100, 98]),
            ..Default::default()
        };
        assert_eq!(material_flags(&mat) & (SKIN | FACE), 0);
        mat.skin = true;
        assert_eq!(material_flags(&mat) & (SKIN | FACE), SKIN);
        mat.face = true;
        assert_eq!(material_flags(&mat) & (SKIN | FACE), SKIN | FACE);
        for mode in [BlendMode::Alpha, BlendMode::Additive] {
            mat.blend = mode;
            assert_eq!(material_flags(&mat) & (SKIN | FACE), 0);
        }
    }

    #[test]
    fn a_shared_material_keeps_two_independent_circulations() {
        let flags = SKIN | FACE | super::super::shaders::MATERIAL_TINTED;
        let mut a = InstanceRaw {
            flags,
            ..Default::default()
        };
        let mut b = a;
        let mut coat = InstanceRaw {
            flags: 64,
            ..Default::default()
        };
        let mut p = Complexion::healthy();
        p.health = 0.25;
        assert!(p.update(0., 0., false, 1., 1.));
        p.apply(&mut a);
        p.apply(&mut coat);
        Complexion::healthy().apply(&mut b);
        assert_eq!(coat.flags, 64);
        assert_eq!(b.flags, flags);
        assert_eq!(a.flags & FLAGS, flags);
        assert_eq!(a.flags >> 24, 255);
        assert_eq!((a.flags >> 9) & 255, 112);
        Complexion::healthy().apply(&mut a);
        assert_eq!(a.flags, flags);
    }

    #[test]
    fn death_and_recovery_follow_time_not_frames() {
        let mut p = Complexion::healthy();
        p.update(0., 0., false, 0., 0.);
        p.health = 0.;
        let mut q = p;
        for _ in 0..90 {
            p.update(1. / 30., 0., true, 0., 0.);
        }
        q.update(3., 0., true, 0., 0.);
        assert_eq!(p.packed, q.packed);
        assert!(p.loss > 0.5 && p.loss < 0.7);
        p.update(30., 0., true, 0., 0.);
        assert_eq!(p.packed, 255 << 9);
        p.health = 1.;
        p.update(20., 0., false, 0., 0.);
        assert_eq!(p.packed, 0);
        assert!(Complexion::healthy().update(0., 0., true, 0., 0.));
    }

    #[test]
    fn running_and_wounds_have_distinct_time_constants() {
        let mut p = Complexion::healthy();
        p.update(0., 0., false, 0., 0.);
        p.update(5., 350., false, 0., 0.);
        assert!(p.effort > 0.9 && p.loss == 0.);
        p.health = 0.1;
        p.update(1., 0., false, 0., 0.);
        assert!(p.loss > 0.3 && p.loss < 0.6 && p.effort > 0.);
        p.update(60., 0., false, 0., 0.);
        assert_eq!((p.packed >> 17) & 127, 0);
        assert!(p.loss < 0.78);
    }

    #[test]
    fn profile_scattering_is_wider_in_red_and_finite_on_the_dark_side() {
        let table = profile();
        assert_eq!(table.len(), (WIDTH * HEIGHT * 4) as usize);
        let edge = (WIDTH * (HEIGHT - 1) + WIDTH / 2) as usize * 4;
        assert!(table[edge] > table[edge + 1] && table[edge + 1] > table[edge + 2]);
        assert_eq!(&table[..4], &[0, 0, 0, 255]);
        assert_eq!(&table[508..512], &[255; 4]);
        for row in table.chunks_exact(WIDTH as usize * 4) {
            for i in 1..WIDTH as usize {
                for channel in 0..3 {
                    assert!(row[4 * i + channel] >= row[4 * (i - 1) + channel]);
                }
            }
        }
    }
}
