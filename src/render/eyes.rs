//! Réponse des pupilles aux lumières de la scène, avant exposition HDR.
//! L'adaptation appartient à l'instance, jamais à la texture d'iris partagée.
use super::{
    camera::FrameUniform,
    shaders::{InstanceRaw, ModelVertex},
    world::transform_point,
};

// Le bit 9 appartient à la circulation uniquement quand SKIN est présent.
// Le même masque est utilisé dans eyes.wgsl.
pub(super) const EYE: u32 = 1 << 9;
pub(super) fn marked(flags: u32) -> bool {
    flags & (super::skin::SKIN | EYE) == EYE
}

pub(super) fn standard_iris(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    [
        "eyeblue.dds",
        "eyedarkbrown.dds",
        "eyedefault.dds",
        "eyegreen.dds",
        "eyeraider.dds",
    ]
    .iter()
    .any(|known| name.eq_ignore_ascii_case(known))
}

pub(crate) struct Eyes {
    pub enabled: bool,
    pub preview: Option<u8>,
    last_time: f32,
}

impl Default for Eyes {
    fn default() -> Self {
        Self {
            enabled: true,
            preview: None,
            last_time: 0.,
        }
    }
}

impl Eyes {
    // Diamètre relatif à l'iris. Le réglage manuel parcourt la plage utile.
    pub fn setting(&self) -> f32 {
        if !self.enabled {
            return -1.;
        }
        self.preview
            .map_or(0., |p| 0.20 + 0.50 * f32::from(p.min(100)) / 100.)
    }

    pub(super) fn elapsed(&mut self, time: f32) -> f32 {
        let dt = (time - self.last_time).max(0.);
        self.last_time = time;
        dt
    }
}

// La sphère d'un acteur animé couvre tout son corps. Prendre un point de son
// œil déformé (moins d'une unité du centre) pour les lumières à courte portée.
pub(super) fn sample_point(flags: u32, vertices: &[ModelVertex]) -> Option<[f32; 3]> {
    if !marked(flags) {
        return None;
    }
    vertices.first().map(|v| v.position)
}

fn luma(rgb: [f32; 4]) -> f32 {
    (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]).max(0.)
}

fn illumination(frame: &FrameUniform, pos: [f32; 3]) -> f32 {
    // L'ambiance du renderer tient déjà compte de la nuit. La pupille
    // réagit à la lumière incidente, indépendamment du gain de la caméra.
    let height = frame.sun_direction[2].max(0.);
    let ambient = luma(frame.ambient) * (1. - 0.68 * frame.horizon[3]);
    let mut light = ambient
        + luma(frame.sunlight) * (0.5 * frame.sun_direction[3] * height + 0.15 * frame.sunlight[3]);
    for i in 0..(frame.light_count[0] as usize).min(frame.light_position.len()) {
        let [x, y, z, r] = frame.light_position[i];
        let d2 = super::distance2(pos, [x, y, z]);
        if r > 0. && d2 < r * r {
            let color = frame.light_color[i];
            light += 0.5 * luma(color) * (1. - d2 / (r * r)).powf(color[3]);
        }
    }
    light
}

fn adapt(previous: f32, light: f32, dt: f32) -> f32 {
    // Courbe artistique en unités linéaires du moteur. La fermeture est plus
    // rapide que la réouverture. Toute première image démarre à l'équilibre.
    let target = 0.20 + 0.50 / (1. + light.max(0.) * 6.0);
    if previous <= 0. || !previous.is_finite() {
        return target;
    }
    let tau = if target < previous { 0.20 } else { 0.85 };
    previous + (target - previous) * (1. - (-dt / tau).exp())
}

pub(super) fn update(
    frame: &FrameUniform,
    dt: f32,
    point: Option<[f32; 3]>,
    instances: &mut [InstanceRaw],
    spheres: &[([f32; 3], f32)],
) {
    // Le matériau est commun à toutes les instances d'un lot.
    if !instances.first().is_some_and(|s| marked(s.flags)) {
        return;
    }
    for (instance, &(center, _)) in instances.iter_mut().zip(spheres) {
        let pos = point.map_or(center, |p| transform_point(&instance.model_matrix, p));
        // Les yeux retenus n'ont pas d'émission. Ce canal f32, initialisé à
        // zéro, garde le diamètre sans agrandir les instances de tout le décor.
        instance.emissive = adapt(instance.emissive, illumination(frame, pos), dt);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pupil_follows_incident_light_and_not_camera_exposure() {
        let mut frame = FrameUniform::new();
        frame.ambient = [0.; 4];
        frame.light_count[0] = 1.;
        frame.sunlight = [0.; 4];
        frame.light_position[0] = [0., 0., 0., 10.];
        frame.light_color[0] = [1., 1., 1., 1.];
        let bright = illumination(&frame, [0.; 3]);
        let dark = illumination(&frame, [10., 0., 0.]);
        assert!(bright > dark);
        assert!(adapt(0., bright, 0.) < adapt(0., dark, 0.));
        frame.tonemap[0] = 7.;
        assert_eq!(illumination(&frame, [0.; 3]), bright);
        frame.sun_direction[2] = 0.9;
        frame.sun_direction[3] = 1.;
        frame.sunlight = [1.; 4];
        assert!(illumination(&frame, [10., 0., 0.]) > dark);
    }

    #[test]
    fn bright_night_palette_does_not_close_the_pupil() {
        let mut frame = FrameUniform::new();
        frame.ambient = [0.388, 0.471, 0.604, 0.];
        frame.sunlight = [1., 0.89, 0.67, 0.];
        frame.sun_direction = [0.22, -0.36, 0.905, 1.];
        frame.sky_upper[3] = 0.;
        let day = adapt(0., illumination(&frame, [0.; 3]), 0.);
        frame.ambient = [0.675, 0.667, 0.843, 0.];
        frame.sunlight = [0.651, 0.749, 0.824, 0.];
        frame.sun_direction = [-0.31, 0.35, -0.88, 0.];
        frame.moon[3] = 1.;
        frame.sky_upper[3] = 1.;
        let sky = crate::game::sky::Atmosphere {
            sun_direction: [0., 0., -1.],
            moon_visibility: 1.,
            ..Default::default()
        };
        super::super::night::Lighting::new(&sky).apply(&mut frame, &sky);
        let night = adapt(0., illumination(&frame, [0.; 3]), 0.);
        assert!(day < 0.32 && night > 0.50, "{day} {night}");
    }

    #[test]
    fn contraction_is_faster_and_independent_of_frame_rate() {
        let dark = adapt(0., 0., 0.);
        let bright = adapt(0., 2., 0.);
        assert!((0.2..=0.7).contains(&bright) && bright < dark);
        assert!(dark - adapt(dark, 2., 0.3) > adapt(bright, 0., 0.3) - bright);
        for hz in [30, 144] {
            let mut radius = dark;
            for _ in 0..hz {
                radius = adapt(radius, 2., 1. / hz as f32);
            }
            assert!((radius - adapt(dark, 2., 1.)).abs() < 1e-5);
        }
        let mut eyes = Eyes::default();
        assert_eq!(eyes.elapsed(5.), 5.);
        assert_eq!(eyes.elapsed(5.), 0.);
    }

    #[test]
    fn skin_bits_never_enable_an_eye() {
        assert!(!marked(super::super::skin::SKIN | EYE));
        assert!(!marked(u32::MAX));
        assert!(marked(EYE));
        assert!(standard_iris("Characters/Eyes/EyeBlue.DDS"));
        assert!(!standard_iris("EyeGhoul.dds"));
        assert!(!standard_iris("EyeGreenMutantHuman.dds"));
        let mut mat = crate::formats::nif::NifMaterial {
            eye: true,
            ..Default::default()
        };
        assert!(marked(super::super::world::material_flags(&mat)));
        mat.glow = Some("custom.dds".into());
        assert!(!marked(super::super::world::material_flags(&mat)));
    }

    #[test]
    fn instance_state_and_preview_remain_independent() {
        let mut frame = FrameUniform::new();
        frame.light_count[0] = 1.;
        frame.light_position[0] = [0., 0., 0., 10.];
        frame.light_color[0] = [1., 1., 1., 1.];
        let mut instances = [InstanceRaw {
            flags: EYE,
            ..Default::default()
        }; 2];
        update(
            &frame,
            0.,
            None,
            &mut instances,
            &[([0.; 3], 1.), ([20.; 3], 1.)],
        );
        assert!(instances[0].emissive < instances[1].emissive);
        let mut mode = Eyes::default();
        assert_eq!(mode.setting(), 0.);
        mode.preview = Some(0);
        assert_eq!(mode.setting(), 0.20);
        mode.preview = Some(100);
        assert_eq!(mode.setting(), 0.70);
        mode.enabled = false;
        assert!(mode.setting() < 0.);
    }
}
