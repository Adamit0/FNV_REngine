//! Lecture des fichiers de configuration du jeu (`Fallout_default.ini` et consorts).
//!
//! Fallout NV range dans ces fichiers une partie des constantes que ses formats binaires ne
//! portent pas : distances d'affichage, pavage des textures de sol, textures de repli. Les lire
//! plutôt que de recaler les mêmes valeurs à l'œil, c'est la différence entre reproduire le jeu
//! et l'imiter — et ça suit automatiquement une installation modée.
//!
//! Le format est un INI minimal : des sections `[Nom]`, des lignes `clé=valeur`, des commentaires
//! introduits par `;`. Pas de guillemets, pas de continuation, pas d'échappement.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

/// Le contenu d'un fichier INI, indexé par `(section, clé)` en minuscules.
#[derive(Debug, Default)]
pub struct Ini {
    values: HashMap<(String, String), String>,
}

impl Ini {
    /// Lit un fichier. Un fichier absent ou illisible donne un INI vide plutôt qu'une erreur :
    /// tous les appelants ont une valeur de repli, et l'absence du fichier n'empêche pas de
    /// jouer.
    pub fn load(path: impl AsRef<Path>) -> Self {
        // Ce fichier vit au-dessus de Data, hors de l'index du VFS. Sous Linux,
        // une casse différente suffisait à perdre les polices et la langue.
        let mut bytes = Vec::new();
        match crate::vfs::open_disk_file(path.as_ref()).and_then(|mut file| file.read_to_end(&mut bytes)) {
            Ok(_) => Self::from_bytes(&bytes),
            Err(_) => Self::default(),
        }
    }

    fn from_bytes(bytes: &[u8]) -> Self {
        use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};

        // Certains éditeurs Windows enregistrent en UTF-16. Seule la marque
        // initiale permet d'en connaître l'ordre des octets.
        if let Some((encoding, skip)) = Encoding::for_bom(bytes)
            && encoding != UTF_8
        {
            return Self::parse(&encoding.decode_without_bom_handling(&bytes[skip..]).0);
        }
        if let Ok(text) = std::str::from_utf8(bytes) {
            return Self::parse(text);
        }

        // Un seul « é » Windows-1252 dans un commentaire faisait perdre tous
        // les réglages. Conserver les parties UTF-8, notamment les noms de textures.
        let mut text = String::with_capacity(bytes.len());
        for chunk in bytes.utf8_chunks() {
            text.push_str(chunk.valid());
            if !chunk.invalid().is_empty() {
                text.push_str(&WINDOWS_1252.decode_without_bom_handling(chunk.invalid()).0);
            }
        }
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut values = HashMap::new();
        let mut section = String::new();

        for line in text.lines() {
            let line = line.split(';').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_lowercase();
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                values.insert((section.clone(), key.trim().to_lowercase()), value.trim().to_string());
            }
        }

        Self { values }
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.values
            .get(&(section.to_lowercase(), key.to_lowercase()))
            .map(String::as_str)
    }

    /// Le profil du joueur ne remplace que les réglages du HUD. Les autres
    /// sections (rendu 3D, commandes, audio...) gardent leurs propres profils.
    pub fn overlay_hud(&mut self, prefs: Self) {
        self.values.extend(prefs.values.into_iter().filter(|((section, key), _)| {
            match section.as_str() {
                "interface" => matches!(key.as_str(), "uhudcolor" | "upipboycolor" | "fhudopacity"
                    | "isafezonex" | "isafezoney" | "isafezonexwide" | "isafezoneywide")
                    || key.starts_with("isystemcolorhudmain") || key.starts_with("isystemcolorpipboy"),
                "interfacefx" => matches!(key.as_str(), "fblurintensityhud" | "fblurradiushud" | "fscanlinefrequencyhud"),
                "gameplay" => key == "bcrosshair",
                _ => false,
            }
        }));
    }

    /// Valeur numérique, ou `default` si la clé manque ou n'est pas un nombre.
    pub fn float(&self, section: &str, key: &str, default: f32) -> f32 {
        self.get(section, key).and_then(|v| v.parse().ok()).unwrap_or(default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
; un commentaire
[Landscape]
bCurrentCellOnly=0
fLandTextureTilingMult=2.0000   ; le pavage
SDefaultLandDiffuseTexture=DirtWasteland01.dds

[Grass]
fGrassFadeRange=1000.0
";

    #[test]
    fn reads_values_from_their_section() {
        let ini = Ini::parse(SAMPLE);
        assert_eq!(ini.float("Landscape", "fLandTextureTilingMult", 1.0), 2.0);
        assert_eq!(ini.get("Landscape", "SDefaultLandDiffuseTexture"), Some("DirtWasteland01.dds"));
        assert_eq!(ini.float("Grass", "fGrassFadeRange", 0.0), 1000.0);
    }

    #[test]
    fn windows_comments_keep_utf8_texture_names() {
        let ini = Ini::from_bytes(b"[Landscape]\r\nTex=For\xc3\xaat.dds ; r\xe9glage\r\nNom=\x8cuvre");
        assert_eq!(ini.get("Landscape", "Tex"), Some("Forêt.dds"));
        assert_eq!(ini.get("Landscape", "Nom"), Some("Œuvre"));
    }

    #[test]
    fn utf8_bom_does_not_hide_the_first_section() {
        let ini = Ini::from_bytes("\u{feff}[Landscape]\r\nTex=Forêt.dds".as_bytes());
        assert_eq!(ini.get("Landscape", "Tex"), Some("Forêt.dds"));
    }

    #[test]
    fn utf16_bom_selects_byte_order() {
        let data = "\u{feff}[Landscape]\r\nTex=Forêt.dds";
        for encode in [u16::to_le_bytes, u16::to_be_bytes] {
            let bytes: Vec<_> = data.encode_utf16().flat_map(encode).collect();
            assert_eq!(Ini::from_bytes(&bytes).get("Landscape", "Tex"), Some("Forêt.dds"));
        }
    }

    /// Les clés du jeu ne sont pas écrites de façon homogène d'un fichier à l'autre.
    #[test]
    fn lookup_ignores_case() {
        let ini = Ini::parse(SAMPLE);
        assert_eq!(ini.float("LANDSCAPE", "flandtexturetilingmult", 1.0), 2.0);
    }

    #[test]
    fn a_mixed_case_ini_keeps_the_language_and_fonts() {
        let root = std::env::temp_dir().join(format!("fnv-ini-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("Fallout_default.ini");
        std::fs::write(
            root.join("fALLOUT_Default.INI"),
            b"[General]\nsLanguage=FRENCH\n[Fonts]\nsFontFile_1=texte.fnt\n",
        ).unwrap();
        let mixed = Ini::load(&path);
        std::fs::write(&path, b"[General]\nsLanguage=ENGLISH\n").unwrap();
        let exact = Ini::load(&path);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(mixed.get("General", "sLanguage"), Some("FRENCH"));
        assert_eq!(mixed.get("Fonts", "sFontFile_1"), Some("texte.fnt"));
        assert_eq!(exact.get("General", "sLanguage"), Some("ENGLISH"));
    }

    /// Une clé absente, une valeur illisible ou un fichier manquant retombent sur le défaut.
    #[test]
    fn missing_values_fall_back() {
        let ini = Ini::parse("[Landscape]\nfLandTextureTilingMult=abc\n");
        assert_eq!(ini.float("Landscape", "fLandTextureTilingMult", 3.0), 3.0);
        assert_eq!(ini.float("Landscape", "fInconnu", 7.0), 7.0);
        assert_eq!(Ini::load("chemin/qui/n/existe/pas.ini").float("A", "b", 5.0), 5.0);
    }

    /// Un commentaire en fin de ligne ne fait pas partie de la valeur.
    #[test]
    fn trailing_comments_are_stripped() {
        assert_eq!(Ini::parse(SAMPLE).float("Landscape", "fLandTextureTilingMult", 0.0), 2.0);
    }
}
