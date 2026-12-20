//! Volumes personnels de REngine. Le fichier de l'installation fournit les valeurs
//! de départ et celles du bouton « Par défaut ». Il n'est jamais ouvert en écriture.

use super::mixer::Levels;
use crate::formats::ini::Ini;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Volume {
    Master,
    Music,
    Effects,
    Speech,
    Footsteps,
}

impl Volume {
    pub const ALL: [Self; 5] = [Self::Master, Self::Music, Self::Effects, Self::Speech, Self::Footsteps];

    fn key(self) -> &'static str {
        match self {
            Self::Master => "fDefaultMasterVolume",
            Self::Music => "fDefaultMusicVolume",
            Self::Effects => "fDefaultEffectsVolume",
            Self::Speech => "fDefaultVoiceVolume",
            Self::Footsteps => "fPlayerFootVolume",
        }
    }

    pub fn value(self, levels: Levels) -> f32 {
        match self {
            Self::Master => levels.master,
            Self::Music => levels.music,
            Self::Effects => levels.effects,
            Self::Speech => levels.speech,
            Self::Footsteps => levels.footsteps,
        }
    }

    pub fn set(self, levels: &mut Levels, value: f32) {
        if !value.is_finite() {
            return;
        }
        let value = value.clamp(0.0, 1.0);
        match self {
            Self::Master => levels.master = value,
            Self::Music => levels.music = value,
            Self::Effects => {
                levels.effects = value;
                levels.interface = value;
            }
            Self::Speech => levels.speech = value,
            Self::Footsteps => levels.footsteps = value,
        }
    }
}

fn read(ini: &Ini, mut levels: Levels) -> Levels {
    for volume in Volume::ALL {
        let value = ini.float("Audio", volume.key(), volume.value(levels));
        volume.set(&mut levels, value);
    }
    levels
}

fn personal(text: &str, defaults: Levels) -> Levels {
    read(&Ini::parse(text.trim_start_matches('\u{feff}')), defaults)
}

/// Ne réécrire que les valeurs connues. Conserver les commentaires et les
/// réglages d'une autre version, même si une clé revient dans une autre section.
fn updated(text: &str, levels: Levels) -> String {
    let newline = if text.is_empty() || text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut output = String::new();
    // Un éditeur Windows peut ajouter le marqueur UTF-8 en tête de fichier.
    let text = if let Some(rest) = text.strip_prefix('\u{feff}') {
        output.push('\u{feff}');
        rest
    } else {
        text
    };
    let mut audio = false;
    let mut insert = None;
    let mut missing = Volume::ALL.to_vec();
    for line in text.lines() {
        let code = line.split(';').next().unwrap_or_default();
        if let Some(name) = code.trim().strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            audio = name.trim().eq_ignore_ascii_case("Audio");
            if audio {
                insert = Some(output.len() + line.len() + newline.len());
            }
        } else if audio
            && let Some((key, old)) = code.split_once('=')
            && let Some(v) = Volume::ALL.into_iter().find(|v| key.trim().eq_ignore_ascii_case(v.key()))
        {
            missing.retain(|&m| m != v);
            let (prefix, suffix) = line.split_at(key.len() + 1);
            output.push_str(prefix);
            output.push_str(&suffix.replacen(old.trim(), &v.value(levels).to_string(), 1));
            output.push_str(newline);
            continue;
        }
        output.push_str(line);
        output.push_str(newline);
    }
    if insert.is_none() {
        output.push_str("[Audio]");
        output.push_str(newline);
    }
    let mut added = String::new();
    for v in missing {
        added.push_str(&format!("{}={}{newline}", v.key(), v.value(levels)));
    }
    output.insert_str(insert.unwrap_or(output.len()), &added);
    output
}

#[derive(Default)]
pub struct Volumes {
    pub levels: Levels,
    pub defaults: Levels,
    saved: Levels,
    path: Option<PathBuf>,
}

impl Volumes {
    pub fn load(game: &Ini) -> Self {
        let path = std::env::home_dir()
            .filter(|p| p.is_absolute())
            .map(|p| p.join("Documents/My Games/FalloutNV/REngine/Audio.ini"));
        Self::from_path(game, path)
    }

    fn from_path(game: &Ini, path: Option<PathBuf>) -> Self {
        let defaults = read(game, Levels::default());
        let text = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let levels = personal(&text, defaults);
        Self { levels, defaults, saved: levels, path }
    }

    /// Une écriture à la sortie du sous-menu, même après un glissement de souris.
    pub fn save(&mut self) -> Result<(), String> {
        if self.levels == self.saved {
            return Ok(());
        }
        let path = self.path.as_ref().ok_or("dossier personnel introuvable")?;
        if path.is_symlink() {
            return Err("Audio.ini est un lien symbolique".into());
        }
        let current = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.to_string()),
        };
        if personal(&current, self.defaults) != self.saved {
            return Err("Audio.ini a été modifié depuis le chargement".into());
        }
        crate::saves::publish(path, updated(&current, self.levels).as_bytes(), true)?;
        self.saved = self.levels;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_volumes_keep_the_previous_level() {
        let levels = read(
            &Ini::parse(
                "[audio]\nfDefaultEffectsVolume=-2\nfDefaultMusicVolume=NaN\nfDefaultVoiceVolume=5\nfPlayerFootVolume=inf",
            ),
            Levels::default(),
        );
        assert_eq!(levels.music, 0.6);
        assert_eq!(levels.effects, 0.0);
        assert_eq!(levels.interface, 0.0);
        assert_eq!(levels.speech, 1.0);
        assert_eq!(levels.footsteps, 0.65);
    }

    #[test]
    fn preferences_keep_comments_and_other_sections() {
        let text = "[aUDio]\nfdefaultMusicVolume = 0.2 ; thème\nAutre=42\n[Suite]\nfDefaultMusicVolume=8\n";
        let output = updated(text, Levels::default());
        assert!(
            output.ends_with("fdefaultMusicVolume = 0.6 ; thème\nAutre=42\n[Suite]\nfDefaultMusicVolume=8\n")
        );
        assert_eq!(output.matches("[aUDio]").count(), 1);
        let ini = Ini::parse(&output);
        for v in Volume::ALL {
            assert_eq!(ini.float("Audio", v.key(), -1.0), v.value(Levels::default()));
        }
        assert_eq!(updated(&output, Levels::default()), output);
        let marked = format!("\u{feff}{text}");
        assert_eq!(personal(&marked, Levels::default()).music, 0.2);
        assert_eq!(updated(&marked, Levels::default()), format!("\u{feff}{output}"));
    }

    #[test]
    fn volumes_survive_a_restart_and_reset_to_the_installation() -> std::io::Result<()> {
        let id = std::thread::current().id();
        let root = std::env::temp_dir().join(format!("fnv-volume-{}-{id:?}", std::process::id()));
        std::fs::create_dir(&root)?;
        let path = root.join("Profil privé/Audio.ini");
        let game = Ini::parse("[Audio]\nfDefaultMusicVolume=0.27\nfDefaultVoiceVolume=0.77");
        let load = || Volumes::from_path(&game, Some(path.clone()));
        let mut first = load();
        first.save().unwrap();
        assert!(!path.exists());
        for (i, v) in Volume::ALL.into_iter().enumerate() {
            v.set(&mut first.levels, i as f32 * 0.15);
        }
        first.save().unwrap();
        let mut next = load();
        assert_eq!(next.levels, first.levels);
        next.levels = next.defaults;
        next.save().unwrap();
        assert_eq!(load().levels.music, 0.27);
        assert_eq!(load().levels.speech, 0.77);
        first.levels.music = 0.99;
        assert!(first.save().is_err());
        assert_eq!(load().levels.music, 0.27);
        std::fs::write(&path, [0xff, 0xfe])?;
        next.levels.music = 0.99;
        assert!(next.save().is_err());
        assert_eq!(std::fs::read(&path)?, [0xff, 0xfe]);
        std::fs::remove_dir_all(root)
    }
}
