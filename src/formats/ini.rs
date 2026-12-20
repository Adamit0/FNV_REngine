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
        std::fs::read(path)
            .map(|bytes| Self::parse(&super::decode_text(&bytes)))
            .unwrap_or_default()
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
    fn a_utf8_bom_does_not_hide_the_first_section() {
        let ini = Ini::parse("\u{feff}[Paysage]\r\nNom=Forêt\r\n");
        assert_eq!(ini.get("Paysage", "Nom"), Some("Forêt"));
    }

    #[test]
    fn windows_comments_do_not_discard_the_whole_file() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("fnv-encodage-{}.ini", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        file.write_all(b"[Landscape]\r\nfLandTextureTilingMult=2.0 ; r\xe9glage\r\nNom=\x8cuvre")
            .unwrap();
        drop(file);
        let ini = Ini::load(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(ini.float("Landscape", "fLandTextureTilingMult", 4.0), 2.0);
        assert_eq!(ini.get("Landscape", "Nom"), Some("Œuvre"));
    }

    /// Les clés du jeu ne sont pas écrites de façon homogène d'un fichier à l'autre.
    #[test]
    fn lookup_ignores_case() {
        let ini = Ini::parse(SAMPLE);
        assert_eq!(ini.float("LANDSCAPE", "flandtexturetilingmult", 1.0), 2.0);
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
