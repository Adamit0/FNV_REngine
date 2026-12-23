//! Éclairage extérieur évalué une fois par image à partir du climat.
//! La visibilité du disque lunaire et la lumière qu'il apporte sont distinctes.
use super::{camera::FrameUniform, shaders::SUN_GAIN};
use crate::game::sky::Atmosphere;

#[derive(Clone, Copy, Debug)]
pub(super) struct Lighting {
    night: f32,
    ambient: f32,
    pub moon: f32,
}

impl Lighting {
    pub fn new(sky: &Atmosphere) -> Self {
        if sky.key.is_some() {
            return Self {
                night: 0.,
                ambient: 1.,
                moon: 0.,
            };
        }
        // Une seule courbe pour l'aube et le crépuscule. La hauteur du soleil
        // suit les fenêtres du climat, sans heure fixe dans le renderer.
        let t = ((0.17 - sky.sun_direction[2]) / 0.48).clamp(0., 1.);
        let night = t * t * (3. - 2. * t);
        let phase = sky.moon_fraction.clamp(0., 1.);
        let moon = sky.moon_visibility * (0.012 + 0.21 * phase);
        // Le WTHR clair donne 0,68 d'ambiance à minuit contre 0,46 à midi.
        // On conserve sa palette et un fond diffus même à la nouvelle lune.
        let ambient = 1. - night * (0.69 - 0.035 * phase * sky.moon_visibility);
        Self {
            night,
            ambient,
            moon,
        }
    }

    pub fn exposure(self, sky: &Atmosphere) -> f32 {
        const KEY: f32 = 1.5;
        const ADAPTATION: f32 = 0.8;
        let light = sky.key.unwrap_or_else(|| {
            let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let direct = luma(sky.sunlight) * (sky.daylight() + self.moon) * SUN_GAIN;
            let daylight = luma(sky.ambient) * self.ambient + direct * 0.4;
            // Une adaptation intégrale annulerait la baisse d'éclairement.
            // La nuit, stabiliser le gain autour de 1,2 pour garder les
            // lampes lisibles et les différences entre phases lunaires.
            daylight + (1.32 - daylight) * self.night
        });
        KEY / light.max(1e-3).powf(ADAPTATION)
    }

    /// Ce que vaut à l'écran la surface la plus claire que le soleil éclaire, `exposure` étant le
    /// gain de l'image. En deçà, rien ne déborde : ni halo, ni traîne.
    ///
    /// Un seuil fixe de 1 prenait un mur blanc pour une lampe. À Zion à 14 h, le soleil et le ciel
    /// donnent ensemble 3,2 à un blanc parfait et 1,9 au sable : la courbe filmique les rendait
    /// à 94 et 87 % d'écran, puis leur propre halo les poussait au blanc pur sur dix mètres.
    /// La nuit, aucun soleil ne porte de surface au-delà de 1 : le seuil y reste.
    pub fn glow_threshold(self, sky: &Atmosphere, exposure: f32) -> f32 {
        /// Le blanc le plus clair des textures éclairées, une peinture fraîche.
        const WHITEST: f32 = 0.9;
        // Sous un toit, un panneau blanc que rien n'éclaire sort à la valeur du gain : une vitre du
        // saloon valait 2,9, et son halo couvrait la moitié du mur. C'est du blanc, pas une lampe.
        if sky.key.is_some() {
            return (exposure * 0.8).max(1.0);
        }
        let peak = |c: [f32; 3]| c[0].max(c[1]).max(c[2]);
        let received = peak(sky.ambient) * self.ambient + peak(sky.sunlight) * sky.daylight() * SUN_GAIN;
        (exposure * received * WHITEST).max(1.0)
    }

    pub fn apply(self, frame: &mut FrameUniform) {
        frame.sunlight[3] = self.moon;
        frame.horizon[3] = self.night;
        if self.night == 0. {
            return;
        }
        // Un peu de ciel diffusé dans la brume sépare les plans même
        // lorsque la météo donne un brouillard entièrement noir.
        for (k, air) in [0.010, 0.015, 0.025].into_iter().enumerate() {
            frame.ambient[k] *= self.ambient;
            frame.fog_color[k] += self.night * (air - 0.7 * frame.fog_color[k]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daylight_and_interiors_keep_their_palette_and_exposure() {
        for key in [None, Some(0.35)] {
            let sky = Atmosphere {
                key,
                sun_direction: [0., 0., if key.is_some() { -1. } else { 1. }],
                sunlight: [1.; 3],
                ambient: [0.5; 3],
                ..Default::default()
            };
            let mut frame = FrameUniform::new();
            frame.update_sky(&sky);
            let before = frame;
            let light = Lighting::new(&sky);
            light.apply(&mut frame);
            assert_eq!(bytemuck::bytes_of(&frame), bytemuck::bytes_of(&before));
            let original = key.unwrap_or(0.5 + 0.4 * SUN_GAIN);
            assert!((light.exposure(&sky) - 1.5 / original.powf(0.8)).abs() < 1e-5);
        }
    }

    /// Une surface blanche en plein soleil n'est pas une source ; une pièce et la nuit gardent
    /// leur seuil, et le crépuscule passe de l'un à l'autre sans saut.
    #[test]
    fn a_sunlit_white_wall_does_not_glow() {
        let mut sky = Atmosphere { ambient: [0.45, 0.5, 0.63], sunlight: [0.95, 0.95, 0.62], ..Default::default() };
        let threshold = |sky: &Atmosphere| {
            let light = Lighting::new(sky);
            let gain = light.exposure(sky);
            (light.glow_threshold(sky, gain), gain)
        };
        sky.sun_direction = [0., 0., 1.];
        let (noon, gain) = threshold(&sky);
        let sand = 0.6 * gain * (0.63 + 0.95 * SUN_GAIN);
        assert!(noon > sand + 0.25, "sable {sand}, seuil {noon}");
        assert!(noon < 4.5, "le disque du soleil et les éclats débordent encore : {noon}");
        sky.sun_direction = [0., 0., -1.];
        assert_eq!(threshold(&sky).0, 1.0);
        let mut previous = 1.0;
        for i in -400..=400 {
            sky.sun_direction[2] = i as f32 * 0.001;
            let (now, _) = threshold(&sky);
            assert!((now - previous).abs() < 0.05, "saut de {previous} à {now}");
            previous = now;
        }
        // Dans une pièce, une vitre blanche sort à la valeur du gain : à peine au-dessus du seuil,
        // elle garde un liseré et perd sa nappe.
        sky.key = Some(0.35);
        let (indoors, gain) = threshold(&sky);
        assert_eq!(indoors, gain * 0.8);
        assert!(gain > 3.0);
        sky.key = Some(3.0);
        assert_eq!(threshold(&sky).0, 1.0, "un hall inondé de lumière garde le seuil du dehors");
    }

    #[test]
    fn moonlight_needs_visibility_and_does_not_change_the_disk_or_lamps() {
        let mut sky = Atmosphere {
            sun_direction: [0., 0., -1.],
            moon_visibility: 1.,
            ..Default::default()
        };
        let new = Lighting::new(&sky);
        sky.moon_fraction = 1.;
        let full = Lighting::new(&sky);
        assert!(new.ambient > 0. && new.ambient < full.ambient);
        assert!(new.moon < full.moon);
        assert_eq!(new.exposure(&sky), full.exposure(&sky));
        let mut frame = FrameUniform::new();
        frame.update_sky(&sky);
        frame.light_color[0] = [1., 0.5, 0.25, 1.];
        let before = frame;
        full.apply(&mut frame);
        assert_eq!(frame.moon, before.moon);
        assert_eq!(frame.light_color, before.light_color);
        assert_eq!(frame.fog_color[3], before.fog_color[3]);
        assert_eq!(frame.sunlight[3], full.moon);
        sky.moon_visibility = 0.;
        let hidden = Lighting::new(&sky);
        assert_eq!(hidden.moon, 0.);
        assert_eq!(hidden.ambient, new.ambient);
    }

    #[test]
    fn twilight_is_continuous_across_the_horizon() {
        let mut sky = Atmosphere {
            ambient: [0.65; 3],
            sunlight: [0.8; 3],
            ..Default::default()
        };
        let mut previous: Option<(f32, f32)> = None;
        for i in -400..=240 {
            sky.sun_direction[2] = i as f32 * 0.001;
            let light = Lighting::new(&sky);
            let gain = light.exposure(&sky);
            if let Some((night, prev_gain)) = previous {
                assert!((0.0..0.004).contains(&(night - light.night)));
                assert!((gain - prev_gain).abs() < 0.03);
            }
            previous = Some((light.night, gain));
        }
    }
}
