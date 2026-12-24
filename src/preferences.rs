//! Un fichier personnel par rubrique du menu. Le même chemin de lecture et
//! d’écriture préserve les réglages inconnus et les fichiers de l’installation.

use crate::formats::ini::Ini;
use std::path::PathBuf;

pub trait Settings: Copy + Default + PartialEq {
    const SECTION: &'static str;
    fn read(ini: &Ini, defaults: Self) -> Self;
    fn fields(self) -> Vec<(&'static str, String)>;
}

pub(crate) fn personal<T: Settings>(text: &str, defaults: T) -> T {
    T::read(&Ini::parse(text.trim_start_matches('\u{feff}')), defaults)
}

/// Ne réécrire que les valeurs connues. Conserver les commentaires et les
/// réglages d'une autre version, même si une clé revient dans une autre section.
pub(crate) fn updated<T: Settings>(text: &str, values: T) -> String {
    let newline = if text.is_empty() || text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut output = String::new();
    // Un éditeur Windows peut ajouter le marqueur UTF-8 en tête de fichier.
    let text = if let Some(rest) = text.strip_prefix('\u{feff}') {
        output.push('\u{feff}');
        rest
    } else {
        text
    };
    let mut active = false;
    let mut insert = None;
    let fields = values.fields();
    let mut missing = fields.clone();
    for line in text.lines() {
        let code = line.split(';').next().unwrap_or_default();
        if let Some(name) = code.trim().strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            active = name.trim().eq_ignore_ascii_case(T::SECTION);
            if active {
                insert = Some(output.len() + line.len() + newline.len());
            }
        } else if active
            && let Some((key, old)) = code.split_once('=')
            && let Some((name, value)) = fields.iter().find(|(name, _)| key.trim().eq_ignore_ascii_case(name))
        {
            missing.retain(|(key, _)| key != name);
            let (prefix, suffix) = line.split_at(key.len() + 1);
            output.push_str(prefix);
            output.push_str(&suffix.replacen(old.trim(), value, 1));
            output.push_str(newline);
            continue;
        }
        output.push_str(line);
        output.push_str(newline);
    }
    if insert.is_none() {
        output.push_str(&format!("[{}]", T::SECTION));
        output.push_str(newline);
    }
    let mut added = String::new();
    for (key, value) in missing {
        added.push_str(&format!("{key}={value}{newline}"));
    }
    output.insert_str(insert.unwrap_or(output.len()), &added);
    output
}

#[derive(Default)]
pub struct Profile<T> {
    pub current: T,
    pub defaults: T,
    saved: T,
    path: Option<PathBuf>,
}

pub(crate) fn directory() -> Option<PathBuf> {
    std::env::home_dir().filter(|p| p.is_absolute()).map(|p| p.join("Documents/My Games/FalloutNV/REngine"))
}

/// Le dossier où le joueur range ses packs. Voir `vfs::packs`.
pub(crate) fn packs() -> Option<PathBuf> {
    directory().map(|dir| dir.join("Packs"))
}

impl<T: Settings> Profile<T> {
    pub fn load(game: &Ini) -> Self {
        let path = directory().map(|p| p.join(format!("{}.ini", T::SECTION)));
        Self::from_path(game, path)
    }

    pub(crate) fn from_path(game: &Ini, path: Option<PathBuf>) -> Self {
        let defaults = T::read(game, T::default());
        let text = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let current = personal(&text, defaults);
        Self { current, defaults, saved: current, path }
    }

    /// Une écriture à la sortie du sous-menu, même après un glissement de souris.
    pub fn save(&mut self) -> Result<(), String> {
        if self.current == self.saved {
            return Ok(());
        }
        let path = self.path.as_ref().ok_or("dossier personnel introuvable")?;
        if path.is_symlink() {
            return Err(format!("{}.ini est un lien symbolique", T::SECTION));
        }
        let current = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.to_string()),
        };
        if personal(&current, self.defaults) != self.saved {
            return Err(format!("{}.ini a été modifié depuis le chargement", T::SECTION));
        }
        crate::saves::publish(path, updated(&current, self.current).as_bytes(), true)?;
        self.saved = self.current;
        Ok(())
    }
}
