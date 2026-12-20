//! Volumes personnels de REngine. Le fichier de l'installation fournit les valeurs
//! de départ et celles du bouton « Par défaut ». Il n'est jamais ouvert en écriture.

use super::mixer::Levels;
use crate::formats::ini::Ini;
use crate::preferences::{Profile, Settings};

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

pub type Volumes = Profile<Levels>;

impl Settings for Levels {
    const SECTION: &'static str = "Audio";

    fn read(ini: &Ini, mut levels: Self) -> Self {
        for volume in Volume::ALL {
            let value = ini.float(Self::SECTION, volume.key(), volume.value(levels));
            volume.set(&mut levels, value);
        }
        levels
    }

    fn fields(self) -> Vec<(&'static str, String)> {
        Volume::ALL.into_iter().map(|v| (v.key(), v.value(self).to_string())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::{personal, updated};

    #[test]
    fn invalid_volumes_keep_the_previous_level() {
        let levels = Levels::read(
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
            v.set(&mut first.current, i as f32 * 0.15);
        }
        first.save().unwrap();
        let mut next = load();
        assert_eq!(next.current, first.current);
        next.current = next.defaults;
        next.save().unwrap();
        assert_eq!(load().current.music, 0.27);
        assert_eq!(load().current.speech, 0.77);
        first.current.music = 0.99;
        assert!(first.save().is_err());
        assert_eq!(load().current.music, 0.27);
        std::fs::write(&path, [0xff, 0xfe])?;
        next.current.music = 0.99;
        assert!(next.save().is_err());
        assert_eq!(std::fs::read(&path)?, [0xff, 0xfe]);
        std::fs::remove_dir_all(root)
    }
}
