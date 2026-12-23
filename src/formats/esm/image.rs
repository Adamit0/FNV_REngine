//! Les effets d'image (`IMAD`) : le flash blanc du réveil, le flou d'un effort, l'éblouissement
//! en sortant de chez Doc, le fondu au noir d'un voyage.
//!
//! Le jeu en a 215. 94 sont animés et s'arrêtent d'eux-mêmes au bout de leur durée ; les 121 autres
//! restent posés jusqu'à ce qu'un script les retire. Chaque réglage est une courbe dont le temps va
//! de 0 à 1, à étirer sur la durée : `VCG01FadeInFromBlackISFX` dure 7 s et son voile blanc tombe de
//! 1 à 0 entre 0 et 0,71 — soit cinq secondes.
//!
//! Les courbes `[i]IAD` vont par deux : ce qui multiplie le réglage de base (`i` de 0 à 0x14), et ce
//! qui s'y ajoute (`0x40 + i`). `VCG01PlayerStrainISFX`, l'effort pour se redresser, double la
//! luminosité et lui retire d'abord 0,75 : l'image s'assombrit une fraction de seconde, puis éclate.

use super::{f32_at, subrecords, u32_at};

/// Une courbe de `N` valeurs, par temps croissant.
type Curve<const N: usize> = Vec<(f32, [f32; N])>;

/// Un effet d'image du plugin.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageEffect {
    /// Durée en secondes. `None` pour un effet qui dure tant qu'on ne le retire pas.
    pub duration: Option<f32>,
    blur: Curve<1>,
    double: Curve<1>,
    radial: Curve<1>,
    tint: Curve<4>,
    fade: Curve<4>,
    /// Ce qui multiplie et ce qui s'ajoute, pour chaque réglage de [`LEVELS`].
    levels: [(Curve<1>, Curve<1>); LEVELS.len()],
}

/// Les réglages de l'image que nous savons rendre, par leur rang dans `[i]IAD` : luminance visée,
/// force du halo, saturation, contraste, luminosité.
const LEVELS: [u8; 5] = [0x04, 0x06, 0x11, 0x12, 0x14];

/// Ce que l'image doit montrer à un instant donné.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grade {
    /// Rayon du flou, dans l'unité du jeu : de 0 à 5 dans les données.
    pub blur: f32,
    /// Écart des deux images de la vision double, en fraction de la largeur.
    pub double: f32,
    /// Force du flou qui fuit vers les bords.
    pub radial: f32,
    /// Teinte de l'image, et sa force.
    pub tint: [f32; 4],
    /// Le voile par-dessus tout le reste : le blanc du réveil, le noir d'un voyage.
    pub fade: [f32; 4],
    pub exposure: f32,
    pub glow: f32,
    pub saturation: f32,
    pub contrast: f32,
    pub brightness: f32,
}

/// L'étalonnage d'un lieu (`IMGS`), que chaque pièce désigne par son `XCIM`.
///
/// 320 des 388 pièces du jeu en portent un. Celui du Prospector Saloon, `ShackInteriorWaste01`,
/// retire 18 % de saturation et teinte l'image à 40 % d'un ambre (1 ; 0,71 ; 0,27) : c'est lui qui
/// jaunit ses vitres blanches et brunit son bois.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub saturation: f32,
    /// Le gris autour duquel le contraste s'ouvre.
    pub middle: f32,
    pub contrast: f32,
    pub brightness: f32,
    pub tint: [f32; 4],
}

impl Look {
    /// `DNAM` n'est qu'une suite de flottants. Ses versions de 33 et 37 valeurs rangent la couleur à
    /// partir de la vingt-cinquième ; celle de 38 a gagné un réglage plus haut, qui la décale d'un.
    pub fn read(body: &[u8]) -> Option<Self> {
        let data = subrecords(body).find(|(sig, _)| *sig == *b"DNAM")?.1;
        let first = match data.len() / 4 {
            33 | 37 => 24,
            38 => 25,
            _ => return None,
        };
        let at = |i: usize| f32_at(data, (first + i) * 4);
        let values: [f32; 8] = std::array::from_fn(at);
        if !values.iter().all(|v| v.is_finite()) {
            return None;
        }
        let [saturation, middle, contrast, brightness, r, g, b, tint] = values;
        Some(Self {
            saturation: saturation.clamp(0.0, 3.0),
            middle: middle.clamp(0.0, 1.0),
            contrast: contrast.clamp(0.0, 3.0),
            brightness: brightness.clamp(0.0, 3.0),
            tint: [r, g, b, tint].map(|v| v.clamp(0.0, 1.0)),
        })
    }
}

impl Default for Grade {
    fn default() -> Self {
        Self {
            blur: 0.0,
            double: 0.0,
            radial: 0.0,
            tint: [1.0, 1.0, 1.0, 0.0],
            fade: [0.0; 4],
            exposure: 1.0,
            glow: 1.0,
            saturation: 1.0,
            contrast: 1.0,
            brightness: 1.0,
        }
    }
}

impl Grade {
    /// Ajoute l'effet d'une autre courbe : les flous s'additionnent, les réglages se multiplient,
    /// les voiles se superposent.
    pub fn add(&mut self, other: &Grade) {
        self.blur += other.blur;
        self.double += other.double;
        self.radial += other.radial;
        self.tint = over(self.tint, other.tint);
        self.fade = over(self.fade, other.fade);
        self.exposure *= other.exposure;
        self.glow *= other.glow;
        self.saturation *= other.saturation;
        self.contrast *= other.contrast;
        self.brightness *= other.brightness;
    }

    /// Rien à changer à l'image : la passe de développement s'en épargne le coût.
    pub fn is_plain(&self) -> bool {
        *self == Self { tint: [self.tint[0], self.tint[1], self.tint[2], 0.0],
            fade: [self.fade[0], self.fade[1], self.fade[2], 0.0], ..Self::default() }
    }
}

/// Un voile par-dessus un autre.
pub fn over(under: [f32; 4], above: [f32; 4]) -> [f32; 4] {
    let alpha = above[3] + under[3] * (1.0 - above[3]);
    if alpha <= 0.0 {
        return [above[0], above[1], above[2], 0.0];
    }
    let mut out = [0.0, 0.0, 0.0, alpha];
    for c in 0..3 {
        out[c] = (above[c] * above[3] + under[c] * under[3] * (1.0 - above[3])) / alpha;
    }
    out
}

impl ImageEffect {
    pub fn read(body: &[u8]) -> Self {
        let mut effect = Self::default();
        for (sig, data) in subrecords(body) {
            match sig {
                b"DNAM" if data.len() >= 8 => {
                    effect.duration = (u32_at(data, 0) & 1 != 0).then(|| f32_at(data, 4).max(0.0));
                }
                b"BNAM" => effect.blur = curve(data),
                b"VNAM" => effect.double = curve(data),
                b"RNAM" => effect.radial = curve(data),
                b"TNAM" => effect.tint = curve(data),
                b"NAM3" => effect.fade = curve(data),
                [kind, b'I', b'A', b'D'] => {
                    for (rank, &level) in LEVELS.iter().enumerate() {
                        match kind {
                            k if *k == level => effect.levels[rank].0 = curve(data),
                            k if *k == level + 0x40 => effect.levels[rank].1 = curve(data),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        effect
    }

    /// L'image à `elapsed` secondes du début de l'effet. `strength` le dose, comme le second
    /// paramètre d'`ApplyImageSpaceModifier`.
    pub fn at(&self, elapsed: f32, strength: f32) -> Grade {
        let time = match self.duration {
            Some(duration) if duration > 0.0 => (elapsed / duration).clamp(0.0, 1.0),
            _ => 0.0,
        };
        let one = |c: &Curve<1>, neutral: f32| {
            let [value] = sample(c, time).unwrap_or([neutral]);
            neutral + (value - neutral) * strength
        };
        let veil = |c: &Curve<4>, neutral: [f32; 4]| {
            let [r, g, b, a] = sample(c, time).unwrap_or(neutral);
            [r, g, b, (a * strength).clamp(0.0, 1.0)]
        };
        let level = |rank: usize| one(&self.levels[rank].0, 1.0) + one(&self.levels[rank].1, 0.0);
        Grade {
            blur: one(&self.blur, 0.0),
            double: one(&self.double, 0.0),
            radial: one(&self.radial, 0.0),
            tint: veil(&self.tint, [1.0, 1.0, 1.0, 0.0]),
            fade: veil(&self.fade, [0.0; 4]),
            exposure: level(0),
            glow: level(1),
            saturation: level(2),
            contrast: level(3),
            brightness: level(4),
        }
    }
}

fn curve<const N: usize>(data: &[u8]) -> Curve<N> {
    data.chunks_exact((N + 1) * 4)
        .map(|key| (f32_at(key, 0), std::array::from_fn(|c| f32_at(key, 4 + c * 4))))
        .collect()
}

fn sample<const N: usize>(keys: &Curve<N>, time: f32) -> Option<[f32; N]> {
    let next = keys.iter().position(|(at, _)| *at >= time);
    match next {
        None => keys.last().map(|(_, value)| *value),
        Some(0) => Some(keys[0].1),
        Some(next) => {
            let ((from, a), (to, b)) = (keys[next - 1], keys[next]);
            let t = if to > from { (time - from) / (to - from) } else { 1.0 };
            Some(std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// Les trois tailles de `DNAM` du jeu : la plus longue décale la couleur d'une valeur.
    #[test]
    fn a_room_look_is_found_in_every_size_of_record() {
        let color = [0.82, 0.07, 1.05, 1.1, 1.0, 0.71, 0.27, 0.4];
        for (count, first) in [(33, 24), (37, 24), (38, 25)] {
            let mut values = vec![9.0f32; count];
            values[first..first + 8].copy_from_slice(&color);
            let look = Look::read(&body(&[(b"DNAM", keys(&values))])).unwrap();
            assert_eq!((look.saturation, look.middle, look.contrast, look.brightness), (0.82, 0.07, 1.05, 1.1));
            assert_eq!(look.tint, [1.0, 0.71, 0.27, 0.4]);
        }
        assert!(Look::read(&body(&[(b"DNAM", keys(&[1.0; 12]))])).is_none(), "une taille inconnue ne se devine pas");
    }

    #[test]
    #[ignore = "nécessite les données du jeu"]
    fn the_saloon_is_amber() {
        let vfs = crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
        let esm = crate::formats::esm::load(&vfs.data_path().join(crate::DEFAULT_ESM)).unwrap();
        let graded = esm.interiors.values().filter(|room| esm.looks.contains_key(&room.look)).count();
        assert!(graded >= 320, "{graded} pièces étalonnées");
        let mojave = esm.worldspace_by_editor_id("WastelandNV").unwrap();
        assert_eq!(esm.looks[&mojave.look].tint.map(|v| (v * 100.0).round()), [98.0, 57.0, 0.0, 33.0]);
        let saloon = esm.interiors.values().find(|room| room.editor_id == "GSProspectorSaloonInterior").unwrap();
        assert_eq!(esm.looks[&saloon.look].tint.map(|v| (v * 100.0).round()), [100.0, 71.0, 27.0, 40.0]);
    }

    fn body(parts: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (sig, data) in parts {
            out.extend_from_slice(*sig);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    /// Le flash blanc du réveil, tel que le plugin l'écrit.
    fn flash() -> ImageEffect {
        let mut head = 1u32.to_le_bytes().to_vec();
        head.extend(7.0f32.to_le_bytes());
        ImageEffect::read(&body(&[
            (b"DNAM", head),
            (b"BNAM", keys(&[0.0, 5.0, 0.5, 3.0, 0.8, 4.0, 1.0, 0.0])),
            (b"NAM3", keys(&[0.0, 1.0, 1.0, 1.0, 1.0, 0.71, 1.0, 1.0, 1.0, 0.0])),
            (b"\x06IAD", keys(&[0.0, 2.0, 0.29, 3.0, 1.0, 1.0])),
            (b"TIAD", keys(&[0.0, -0.75, 1.0, 0.0])),
        ]))
    }

    #[test]
    fn the_white_flash_clears_over_five_of_its_seven_seconds() {
        let flash = flash();
        assert_eq!(flash.duration, Some(7.0));
        let start = flash.at(0.0, 1.0);
        assert_eq!((start.blur, start.fade, start.glow), (5.0, [1.0; 4], 2.0));
        assert!((start.brightness - 0.25).abs() < 1e-6);
        let half = flash.at(3.5, 1.0);
        assert!((half.blur - 3.0).abs() < 1e-5 && half.fade[3] > 0.2 && half.fade[3] < 0.4);
        let end = flash.at(9.0, 1.0);
        assert!(end.is_plain(), "{end:?}");
    }

    #[test]
    fn strength_doses_an_effect_and_veils_stack() {
        let half = flash().at(0.0, 0.5);
        assert_eq!((half.blur, half.fade[3], half.glow), (2.5, 0.5, 1.5));
        let mut both = half;
        both.add(&Grade { fade: [0.0, 0.0, 0.0, 0.5], ..Default::default() });
        // La moitié de noir par-dessus la moitié de blanc : trois quarts de voile, un tiers blanc.
        assert!((both.fade[3] - 0.75).abs() < 1e-6 && (both.fade[0] - 1.0 / 3.0).abs() < 1e-6);
        assert!(!both.is_plain() && Grade::default().is_plain());
    }
}
