//! Polices bitmap de Gamebryo (`.fnt`), celles de toute l'interface de Fallout New Vegas.
//!
//! Une police tient en deux fichiers : un `.fnt` de 14 632 octets — un en-tête puis les métriques
//! des 256 caractères d'une page de code — et un atlas `.dds` où les glyphes sont dessinés. Le
//! `.fnt` ne dit pas dans quel fichier chercher l'atlas au sens du VFS : il en donne le *nom*
//! (`Monofonto_Large_0_Lod_A`), et c'est au lecteur de reconstituer le chemin.
//!
//! Le format n'est documenté nulle part : sa disposition a été retrouvée en constatant que
//! `(taille du fichier - 296) / 256` tombe pile sur 56 octets par caractère, puis en recoupant les
//! champs avec ce qu'on sait des glyphes — le point-virgule descend sous la ligne de base,
//! l'apostrophe flotte au-dessus, l'espace n'a pas d'image mais avance quand même.
//!
//! Rien ici ne dépend du GPU : le module produit des rectangles et des métriques, `render::ui` en
//! fait des triangles.

use std::collections::HashMap;

use crate::formats::ini::Ini;

/// Les numéros employés dans le XML ne dépendent pas de l'ordre des fichiers sur disque.
/// Une copie de Data seule n'a pas le fichier INI, qui se trouve un cran au-dessus.
/// Garder toute configuration explicite, même partielle, pour respecter les mods.
pub fn files(settings: &Ini, exists: impl Fn(&str) -> bool) -> Vec<(usize, &str)> {
    let configured: Vec<_> = (1..=16)
        .filter_map(|i| settings.get("Fonts", &format!("sFontFile_{i}")).map(|path| (i, path)))
        .collect();
    if !configured.is_empty() {
        return configured;
    }
    const DEFAULTS: [&str; 9] = [
        r"textures\fonts\glow_monofonto_large.fnt",
        r"textures\fonts\monofonto_large.fnt",
        r"textures\fonts\glow_monofonto_medium.fnt",
        r"textures\fonts\monofonto_verylarge02_dialogs2.fnt",
        r"textures\fonts\fixedsys_comp_uniform_width.fnt",
        r"textures\fonts\glow_monofonto_vl_dialogs.fnt",
        r"textures\fonts\baked-in_monofonto_large.fnt",
        r"textures\fonts\glow_futura_caps_large.fnt",
        r"textures\fonts\nvfont_test.fnt",
    ];
    DEFAULTS
        .into_iter()
        .enumerate()
        .filter_map(|(i, path)| exists(path).then_some((i + 1, path)))
        .collect()
}

/// La mesure des tuiles et le dessin doivent choisir la même police si un numéro manque.
/// L'ordre d'une table de hachage change d'une table à l'autre.
pub fn select<T>(fonts: &HashMap<usize, T>, index: usize) -> Option<&T> {
    fonts.get(&index).or_else(|| fonts.get(&1)).or_else(|| {
        fonts.iter().min_by_key(|(id, _)| *id).map(|(_, font)| font)
    })
}

/// Taille de l'en-tête, avant les métriques du premier caractère.
const HEADER_SIZE: usize = 296;
/// Taille des métriques d'un caractère.
const GLYPH_SIZE: usize = 56;
/// Nombre de caractères décrits : une page de code d'un octet, entièrement énumérée.
const GLYPH_COUNT: usize = 256;

/// Où trouver un caractère dans l'atlas, et la place qu'il occupe sur une ligne.
#[derive(Debug, Default, Clone, Copy)]
pub struct Glyph {
    /// Coin haut-gauche dans l'atlas, en coordonnées de texture.
    pub uv_min: [f32; 2],
    /// Coin bas-droit dans l'atlas.
    pub uv_max: [f32; 2],
    /// Dimensions du dessin, en pixels.
    pub size: [f32; 2],
    /// Blanc à laisser avant le dessin (approche gauche).
    pub bearing: f32,
    /// De combien le curseur avance après ce caractère, en pixels : les deux approches plus la
    /// largeur du dessin.
    pub advance: f32,
    /// Hauteur du haut du dessin au-dessus de la ligne de base. Négative pour rien : c'est elle
    /// qui aligne les lettres entre elles, et qui fait descendre les jambages du `g` et du `p`.
    pub ascent: f32,
}

impl Glyph {
    /// `true` si le caractère a un dessin. L'espace n'en a pas, mais avance quand même.
    pub fn is_drawn(&self) -> bool {
        self.size[0] > 0.0 && self.size[1] > 0.0
    }
}

pub struct BitmapFont {
    /// Hauteur d'une ligne, en pixels — la taille nominale de la police.
    pub line_height: f32,
    /// Hauteur des capitales au-dessus de la ligne de base, halo compris : la plus grande
    /// ascendante des lettres `A`-`Z` et des chiffres. C'est elle qui place la ligne de base
    /// sous le haut d'une ligne de texte — voir [`BitmapFont::baseline`].
    pub cap_ascent: f32,
    /// Nom de l'atlas, tel que le fichier le déclare, sans dossier ni extension.
    pub atlas: String,
    glyphs: Box<[Glyph; GLYPH_COUNT]>,
}

/// Un atlas de police brut. Sur les neuf atlas `.tex` du jeu, huit sont
/// aussi livrés en DDS. La police 9 n'a que son exemplaire brut.
pub struct RawAtlas {
    pub width: u32,
    pub height: u32,
    bytes: Vec<u8>,
}

impl RawAtlas {
    /// En-tête de deux entiers, puis une seule image BGRA de haut en bas.
    /// La mesure du texte vérifie sa présence sans en convertir les pixels.
    pub fn parse(bytes: Vec<u8>) -> Option<Self> {
        let width = u32::from_le_bytes(*bytes.first_chunk()?);
        let height = u32::from_le_bytes(*bytes.get(4..)?.first_chunk()?);
        let size = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        (size > 0 && size == bytes.len() - 8).then_some(Self { width, height, bytes })
    }

    pub fn into_rgba(mut self) -> Vec<u8> {
        self.bytes.drain(..8);
        let (pixels, _) = self.bytes.as_chunks_mut::<4>();
        for pixel in pixels {
            pixel.swap(0, 2);
        }
        self.bytes
    }
}

impl BitmapFont {
    /// Distance du haut d'une ligne de texte à sa ligne de base.
    ///
    /// Le dessin d'une capitale commence alors exactement en haut de la ligne. La hauteur
    /// nominale ne convient pas : les polices à halo comptent le halo dans chaque dessin, et
    /// `Baked-in_Monofonto_Large` (ligne de 36) dessine son `A` sur 36 pixels pour une
    /// ascendante de 30. Posée à 36 sous le haut, la ligne de base enfonçait les lettres de
    /// 6 pixels : dans les menus du jeu, le texte touchait le bas du cadre de sélection au lieu
    /// d'y être centré.
    pub fn baseline(&self) -> f32 {
        self.cap_ascent
    }

    /// Chemin de l'atlas dans le VFS. Les polices vivent toutes dans le même dossier, et le
    /// `.fnt` n'en donne que le nom de fichier.
    pub fn atlas_path(&self) -> String {
        format!("textures\\fonts\\{}.dds", self.atlas)
    }

    pub fn raw_atlas_path(&self) -> String {
        format!(r"textures\fonts\{}.tex", self.atlas)
    }

    /// Le caractère demandé, ou son remplaçant quand la police ne le dessine pas.
    pub fn glyph(&self, c: char) -> Option<&Glyph> {
        let at = |c: char| code_point(c).and_then(|i| self.glyphs.get(i as usize));
        match at(c) {
            // Un glyphe vide mais qui avance, c'est l'espace : parfaitement légitime.
            Some(g) if g.is_drawn() || g.advance > 0.0 => Some(g),
            _ => at(substitute(c)?),
        }
    }

    /// Largeur d'un texte rendu à l'échelle 1, en pixels.
    pub fn measure(&self, text: &str) -> f32 {
        text.chars().filter_map(|c| self.glyph(c)).map(|g| g.advance).sum()
    }

    /// Coupe un texte aux espaces pour qu'aucune ligne ne dépasse `width` pixels.
    ///
    /// Un mot plus large que la boîte reste sur sa propre ligne et déborde : le tronquer au milieu
    /// serait pire, et le cas ne se présente pas dans les textes du jeu. Les retours à la ligne
    /// du texte sont gardés.
    pub fn wrap(&self, text: &str, width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut current = String::new();
            for word in paragraph.split_whitespace() {
                let candidate = if current.is_empty() { word.to_string() } else { format!("{current} {word}") };
                if self.measure(&candidate) <= width || current.is_empty() {
                    current = candidate;
                } else {
                    lines.push(std::mem::replace(&mut current, word.to_string()));
                }
            }
            lines.push(current);
        }
        lines
    }
}

/// Décode un `.fnt`. Renvoie `None` si le fichier n'a pas la taille attendue — mieux vaut une
/// interface sans texte qu'un moteur qui refuse de démarrer.
pub fn parse(bytes: &[u8]) -> Option<BitmapFont> {
    if bytes.len() < HEADER_SIZE + GLYPH_COUNT * GLYPH_SIZE {
        return None;
    }

    let line_height = f32_at(bytes, 0);
    if !(line_height.is_finite() && line_height > 0.0) {
        return None;
    }

    // Le nom de l'atlas occupe un tampon de chemin Windows, terminé par un octet nul et rempli de
    // zéros ensuite.
    let name = &bytes[12..12 + 260];
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let atlas = String::from_utf8_lossy(&name[..end]).into_owned();
    if atlas.is_empty() {
        return None;
    }

    let mut glyphs = Box::new([Glyph::default(); GLYPH_COUNT]);
    for (index, glyph) in glyphs.iter_mut().enumerate() {
        *glyph = parse_glyph(&bytes[HEADER_SIZE + index * GLYPH_SIZE..]);
    }

    let cap_ascent = ('A'..='Z')
        .chain('0'..='9')
        .map(|c| glyphs[c as usize])
        .filter(Glyph::is_drawn)
        .map(|g| g.ascent)
        .fold(0.0_f32, f32::max);
    let cap_ascent = if cap_ascent > 0.0 { cap_ascent } else { line_height };

    Some(BitmapFont { line_height, cap_ascent, atlas, glyphs })
}

/// Décode les 56 octets de métriques d'un caractère.
///
/// Les huit premiers flottants après le champ inutilisé donnent les quatre coins du rectangle dans
/// l'atlas, dans l'ordre haut-gauche, haut-droit, bas-gauche, bas-droit. On n'en garde que les
/// extrêmes : le rectangle est toujours aligné sur les axes, les quatre points sont donc
/// redondants.
///
/// Viennent ensuite la largeur et la hauteur du dessin, puis ses deux **approches** — le blanc à
/// laisser avant et après. La somme des trois est l'avance du curseur, et c'est ce découpage qui
/// explique l'espace : il n'a pas de dessin, juste une approche. La police
/// `Fixedsys_Comp_uniform_width` le confirme, elle dont les 94 caractères imprimables avancent
/// tous exactement de 17 pixels une fois les approches comptées.
fn parse_glyph(data: &[u8]) -> Glyph {
    let corners: [[f32; 2]; 4] = std::array::from_fn(|i| [f32_at(data, 4 + i * 8), f32_at(data, 8 + i * 8)]);
    let fold = |axis: usize, f: fn(f32, f32) -> f32| corners.iter().map(|c| c[axis]).fold(corners[0][axis], f);

    let size = [f32_at(data, 36), f32_at(data, 40)];
    let left = f32_at(data, 44);
    let right = f32_at(data, 48);

    Glyph {
        uv_min: [fold(0, f32::min), fold(1, f32::min)],
        uv_max: [fold(0, f32::max), fold(1, f32::max)],
        size,
        bearing: left,
        // Les polices à halo déclarent une approche droite négative — leur dessin déborde
        // volontairement sur le voisin. L'avance, elle, ne peut pas reculer.
        advance: (left + size[0] + right).max(0.0),
        ascent: f32_at(data, 52),
    }
}

/// Caractère de remplacement pour ceux que les polices du jeu ne dessinent pas.
///
/// Leurs atlas s'arrêtent aux lettres accentuées et à la ponctuation ASCII : la typographie fine
/// — tirets cadratins, guillemets courbes, points de suspension — n'y figure pas, et un texte qui
/// en contient perdrait silencieusement des caractères.
fn substitute(c: char) -> Option<char> {
    Some(match c {
        '—' | '–' | '‒' => '-',
        '’' | '‘' | '‚' => '\'',
        '“' | '”' | '„' | '«' | '»' => '"',
        '…' => '.',
        '•' | '·' => '.',
        'œ' => 'o',
        'Œ' => 'O',
        '\u{202F}' | '\u{2009}' => ' ',
        _ => return None,
    })
}

/// Position d'un caractère dans la page de code de la police.
///
/// Les fichiers du jeu sont encodés en Windows-1252 — la version française remplit tout le haut de
/// la table avec les lettres accentuées. Rust manipule de l'UTF-8 : il faut donc refaire le chemin
/// inverse, sans quoi le moindre « é » d'un écran de chargement disparaît.
fn code_point(c: char) -> Option<u8> {
    // L'espace insécable sépare le mot du point d'exclamation dans tous les textes français du
    // jeu, et aucune police ne lui donne de dessin : on le ramène à une espace ordinaire.
    if c == '\u{00A0}' {
        return Some(b' ');
    }
    // Latin-1 et Windows-1252 coïncident partout sauf entre 0x80 et 0x9F, où la seconde loge la
    // ponctuation typographique au lieu de caractères de contrôle.
    if (c as u32) < 0x80 || (0xA0..=0xFF).contains(&(c as u32)) {
        return Some(c as u8);
    }
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}',
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
    ];
    HIGH.iter().position(|&h| h == c).map(|i| 0x80 + i as u8)
}

fn f32_at(data: &[u8], offset: usize) -> f32 {
    data.get(offset..offset + 4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fabrique un `.fnt` minimal : la hauteur de ligne, le nom de l'atlas, et les métriques
    /// posées sur quelques caractères.
    fn build(line_height: f32, atlas: &str, glyphs: &[(u8, [f32; 6])]) -> Vec<u8> {
        let mut f = vec![0u8; HEADER_SIZE + GLYPH_COUNT * GLYPH_SIZE];
        f[0..4].copy_from_slice(&line_height.to_le_bytes());
        f[12..12 + atlas.len()].copy_from_slice(atlas.as_bytes());

        for &(code, [u0, v0, u1, v1, width, height]) in glyphs {
            let base = HEADER_SIZE + code as usize * GLYPH_SIZE;
            let corners = [[u0, v0], [u1, v0], [u0, v1], [u1, v1]];
            for (i, [u, v]) in corners.into_iter().enumerate() {
                f[base + 4 + i * 8..base + 8 + i * 8].copy_from_slice(&u.to_le_bytes());
                f[base + 8 + i * 8..base + 12 + i * 8].copy_from_slice(&v.to_le_bytes());
            }
            f[base + 36..base + 40].copy_from_slice(&width.to_le_bytes());
            f[base + 40..base + 44].copy_from_slice(&height.to_le_bytes());
            f[base + 52..base + 56].copy_from_slice(&height.to_le_bytes()); // ascendante
        }
        f
    }

    #[test]
    fn a_data_only_copy_keeps_the_original_font_numbers() {
        let settings = Ini::default();
        let fonts = files(&settings, |p| p.ends_with("medium.fnt") || p.contains("fixedsys"));
        assert_eq!(fonts.iter().map(|&(i, _)| i).collect::<Vec<_>>(), [3, 5]);
        assert!(files(&settings, |_| false).is_empty());
    }

    #[test]
    fn a_custom_font_list_is_not_supplemented_or_replaced() {
        let settings = Ini::parse("[fONts]\nsFONTfile_3=Police perso.fnt\nsFontFile_16=Autre.fnt");
        for present in [true, false] {
            assert_eq!(files(&settings, |_| present), [(3, "Police perso.fnt"), (16, "Autre.fnt")]);
        }
    }

    #[test]
    fn missing_fonts_fall_back_to_the_lowest_loaded_number() {
        let mut fonts = HashMap::from([(5, "console"), (3, "texte")]);
        assert_eq!(select(&fonts, 5), Some(&"console"));
        assert_eq!(select(&fonts, 7), Some(&"texte"));
        fonts.insert(1, "menu");
        assert_eq!(select(&fonts, 7), Some(&"menu"));
        fonts.clear();
        assert!(select(&fonts, 1).is_none());
    }

    #[test]
    fn reads_the_header_and_the_atlas_name() {
        let font = parse(&build(31.0, "Monofonto_Large_0_Lod_A", &[])).expect("police valide");
        assert_eq!(font.line_height, 31.0);
        assert_eq!(font.atlas, "Monofonto_Large_0_Lod_A");
        assert_eq!(font.atlas_path(), "textures\\fonts\\Monofonto_Large_0_Lod_A.dds");
    }

    #[test]
    fn a_raw_font_atlas_has_bgra_pixels_and_a_distinct_path() {
        let font = parse(&build(16., "exemple", &[])).unwrap();
        assert_eq!(font.raw_atlas_path(), r"textures\fonts\exemple.tex");
        let atlas = RawAtlas::parse(vec![2, 0, 0, 0, 1, 0, 0, 0, 3, 2, 1, 4, 7, 6, 5, 0]).unwrap();
        assert_eq!((atlas.width, atlas.height), (2, 1));
        assert_eq!(atlas.into_rgba(), [1, 2, 3, 4, 5, 6, 7, 0]);
    }

    #[test]
    fn a_raw_atlas_must_contain_every_pixel_exactly_once() {
        assert!(RawAtlas::parse(vec![0; 7]).is_none());
        assert!(RawAtlas::parse(vec![0; 8]).is_none());
        assert!(RawAtlas::parse(vec![255; 8]).is_none());
        for size in [3, 5] {
            let mut bytes = vec![1, 0, 0, 0, 1, 0, 0, 0];
            bytes.resize(8 + size, 255);
            assert!(RawAtlas::parse(bytes).is_none());
        }
    }

    #[test]
    fn reads_the_rectangle_of_a_character() {
        let font = parse(&build(31.0, "atlas", &[(b'A', [0.25, 0.5, 0.30, 0.60, 15.0, 26.0])])).unwrap();
        let a = font.glyph('A').expect("le A doit être décrit");
        assert_eq!(a.uv_min, [0.25, 0.5]);
        assert_eq!(a.uv_max, [0.30, 0.60]);
        assert_eq!(a.size, [15.0, 26.0]);
        assert!(a.is_drawn());
    }

    /// L'espace n'a pas de dessin, seulement une approche : c'est elle qui le fait avancer.
    #[test]
    fn a_blank_character_still_advances() {
        let mut bytes = build(31.0, "atlas", &[]);
        let base = HEADER_SIZE + b' ' as usize * GLYPH_SIZE;
        bytes[base + 48..base + 52].copy_from_slice(&7.0f32.to_le_bytes());

        let font = parse(&bytes).unwrap();
        let space = font.glyph(' ').unwrap();
        assert!(!space.is_drawn());
        assert_eq!(space.advance, 7.0);
    }

    /// L'avance additionne les deux approches et le dessin ; le dessin, lui, est décalé de
    /// l'approche gauche seule.
    #[test]
    fn the_advance_includes_both_bearings() {
        let mut bytes = build(25.0, "atlas", &[(b'A', [0.0, 0.0, 0.1, 0.1, 14.0, 20.0])]);
        let base = HEADER_SIZE + b'A' as usize * GLYPH_SIZE;
        bytes[base + 44..base + 48].copy_from_slice(&1.0f32.to_le_bytes()); // approche gauche
        bytes[base + 48..base + 52].copy_from_slice(&2.0f32.to_le_bytes()); // approche droite

        let font = parse(&bytes).unwrap();
        let a = font.glyph('A').unwrap();
        assert_eq!(a.bearing, 1.0);
        assert_eq!(a.advance, 17.0);
    }

    /// Une approche droite négative — les polices à halo en déclarent — ne fait pas reculer le
    /// curseur.
    #[test]
    fn a_negative_bearing_never_moves_the_pen_backwards() {
        let mut bytes = build(52.0, "atlas", &[(b'A', [0.0, 0.0, 0.1, 0.1, 4.0, 20.0])]);
        let base = HEADER_SIZE + b'A' as usize * GLYPH_SIZE;
        bytes[base + 48..base + 52].copy_from_slice(&(-14.0f32).to_le_bytes());
        assert_eq!(parse(&bytes).unwrap().glyph('A').unwrap().advance, 0.0);
    }

    /// Les atlas du jeu ne contiennent pas la typographie fine : elle se rabat sur l'ASCII le
    /// plus proche plutôt que de disparaître.
    #[test]
    fn missing_characters_fall_back_to_ascii() {
        let font = parse(&build(
            31.0,
            "atlas",
            &[(b'-', [0.0, 0.0, 0.1, 0.1, 8.0, 4.0]), (b'\'', [0.1, 0.0, 0.2, 0.1, 5.0, 10.0])],
        ))
        .unwrap();
        assert_eq!(font.glyph('—').map(|g| g.size), Some([8.0, 4.0]), "le tiret cadratin devient un trait");
        assert_eq!(font.glyph('’').map(|g| g.size), Some([5.0, 10.0]), "l'apostrophe courbe devient droite");
        // Sans remplaçant connu, le caractère est simplement ignoré.
        assert!(font.glyph('日').is_none());
    }

    /// Les textes du jeu sont en Windows-1252 : un « é » doit tomber sur la case 0xE9 de la
    /// police, pas sur les deux octets de son écriture UTF-8.
    #[test]
    fn french_letters_land_on_their_windows_1252_slot() {
        assert_eq!(code_point('é'), Some(0xE9));
        assert_eq!(code_point('À'), Some(0xC0));
        assert_eq!(code_point('œ'), Some(0x9C));
        assert_eq!(code_point('€'), Some(0x80));
        // L'espace insécable des textes du jeu se rabat sur une espace ordinaire.
        assert_eq!(code_point('\u{00A0}'), Some(b' '));
        // Hors de la page de code : le caractère est ignoré plutôt que de sortir un glyphe faux.
        assert_eq!(code_point('日'), None);
    }

    #[test]
    fn measuring_adds_up_the_advances() {
        let font = parse(&build(
            31.0,
            "atlas",
            &[(b'A', [0.0, 0.0, 0.1, 0.1, 15.0, 26.0]), (b'B', [0.1, 0.0, 0.2, 0.1, 14.0, 26.0])],
        ))
        .unwrap();
        assert_eq!(font.measure("AB"), 29.0);
        // Un caractère absent de la page de code ne compte pas.
        assert_eq!(font.measure("A日B"), 29.0);
    }

    #[test]
    fn rejects_a_truncated_file() {
        assert!(parse(&[0u8; 128]).is_none());
        // Un fichier de la bonne taille mais vide n'a ni hauteur de ligne ni atlas.
        assert!(parse(&vec![0u8; HEADER_SIZE + GLYPH_COUNT * GLYPH_SIZE]).is_none());
    }
}
