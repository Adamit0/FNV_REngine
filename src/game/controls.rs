//! Réglages de la souris et de la manette. Le curseur des menus et les
//! déplacements de caméra que demandent les scripts gardent leur échelle.

use crate::formats::ini::Ini;
use crate::preferences::Settings;
use crate::render::camera::MOUSE_SENSITIVITY;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    sensitivity: f32,
    pub invert_y: bool,
    pub pad: Gamepad,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gamepad {
    pub layout: Layout,
    pub toggle_aim: bool,
    pub speed: f32,
    pub dead_zone: f32,
    pub rumble: f32,
    pub adaptive: bool,
}

/// Disposition des boutons en jeu. Les choix du menu restent accessibles avec les mêmes touches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Vegas,
    Fallout4,
    Jumper,
    Southpaw,
}

impl Layout {
    pub const ALL: [Self; 4] = [Self::Vegas, Self::Fallout4, Self::Jumper, Self::Southpaw];

    pub fn adjust(&mut self, step: Option<i32>) {
        let index = *self as usize;
        let n = Self::ALL.len();
        *self = Self::ALL[match step {
            Some(s) if s < 0 => index.saturating_sub(1),
            Some(_) => (index + 1).min(n - 1),
            None => (index + 1) % n,
        }];
    }
}

impl Default for Gamepad {
    fn default() -> Self {
        Self { layout: Layout::Vegas, toggle_aim: false, speed: 0.5, dead_zone: 0.15, rumble: 0.6, adaptive: false }
    }
}

impl Default for Controls {
    fn default() -> Self {
        Self { sensitivity: MOUSE_SENSITIVITY, invert_y: false, pad: Gamepad::default() }
    }
}

impl Controls {
    pub fn motion(self, dx: f32, dy: f32) -> (f32, f32) {
        let gain = self.sensitivity / MOUSE_SENSITIVITY;
        let dy = if self.invert_y { -dy } else { dy };
        (dx * gain, dy * gain)
    }

    // Une demi-jauge de chaque côté de la vitesse habituelle.
    // Un quart de jauge double la vitesse ou la divise par deux.
    pub fn position(self) -> f32 {
        0.5 + 0.25 * (self.sensitivity / MOUSE_SENSITIVITY).log2()
    }

    pub fn set_position(&mut self, position: f32) {
        self.sensitivity = MOUSE_SENSITIVITY * (4.0 * position.clamp(0.0, 1.0) - 2.0).exp2();
    }
}

impl Settings for Controls {
    const SECTION: &'static str = "Controls";

    fn read(ini: &Ini, mut mouse: Self) -> Self {
        let sensitivity = ini.float(Self::SECTION, "fMouseSensitivity", mouse.sensitivity);
        if sensitivity.is_finite() && sensitivity > 0.0 {
            mouse.sensitivity = sensitivity.clamp(MOUSE_SENSITIVITY / 4.0, MOUSE_SENSITIVITY * 4.0);
        }
        match ini.get(Self::SECTION, "bInvertYValues") {
            Some("0") => mouse.invert_y = false,
            Some("1") => mouse.invert_y = true,
            _ => {}
        }
        let gauge = |key, old, limit| {
            let value = ini.float(Self::SECTION, key, old);
            if value.is_finite() { value.clamp(0.0, limit) } else { old }
        };
        mouse.pad.speed = gauge("fPadSpeed", mouse.pad.speed, 1.0);
        mouse.pad.dead_zone = gauge("fPadDeadZone", mouse.pad.dead_zone, 0.5);
        mouse.pad.rumble = gauge("fPadRumble", mouse.pad.rumble, 1.0);
        if let Some(layout) = ini.get(Self::SECTION, "iPadLayout").and_then(|s| s.parse::<usize>().ok()).and_then(|i| Layout::ALL.get(i)) {
            mouse.pad.layout = *layout;
        }
        match ini.get(Self::SECTION, "bPadToggleAim") {
            Some("0") => mouse.pad.toggle_aim = false,
            Some("1") => mouse.pad.toggle_aim = true,
            _ => {}
        }
        match ini.get(Self::SECTION, "bPadAdaptiveTriggers") {
            Some("0") => mouse.pad.adaptive = false,
            Some("1") => mouse.pad.adaptive = true,
            _ => {}
        }
        mouse
    }

    fn fields(self) -> Vec<(&'static str, String)> {
        vec![
            ("fMouseSensitivity", self.sensitivity.to_string()),
            ("bInvertYValues", u8::from(self.invert_y).to_string()),
            ("iPadLayout", (self.pad.layout as usize).to_string()),
            ("bPadToggleAim", u8::from(self.pad.toggle_aim).to_string()),
            ("fPadSpeed", self.pad.speed.to_string()),
            ("fPadDeadZone", self.pad.dead_zone.to_string()),
            ("fPadRumble", self.pad.rumble.to_string()),
            ("bPadAdaptiveTriggers", u8::from(self.pad.adaptive).to_string()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::{personal, updated};
    use crate::render::camera::Camera;

    #[test]
    fn default_motion_is_unchanged_and_inverting_only_reverses_pitch() {
        let mut mouse = Controls::default();
        assert_eq!(mouse.motion(43.5, -18.25), (43.5, -18.25));
        for (i, gain) in [0.25, 0.5, 1.0, 2.0, 4.0].into_iter().enumerate() {
            mouse.set_position(i as f32 / 4.0);
            for invert in [false, true] {
                mouse.invert_y = invert;
                let mut camera = Camera::spawn([0.0; 3], 1.0, 1000.0);
                camera.yaw = 0.0;
                camera.pitch = 0.0;
                let (dx, dy) = mouse.motion(80.0, 40.0);
                camera.look_from_mouse(dx, dy);
                assert!((camera.yaw + 0.2 * gain).abs() < 1e-6);
                let pitch = if invert { 0.1 } else { -0.1 };
                assert!((camera.pitch - pitch * gain).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn invalid_settings_do_not_freeze_or_reverse_the_mouse() {
        let base = personal("[controls]\nfMouseSensitivity=.005\nbInvertyValues=1", Controls::default());
        assert_eq!(base.motion(2.0, 1.0), (4.0, -2.0));
        for bad in ["0", "-1", "NaN", "inf", "absent"] {
            assert_eq!(personal(&format!("[Controls]\nfMouseSensitivity={bad}\nbInvertYValues=2"), base), base);
        }
        for (value, ratio) in [("1e-7", 0.25), ("1e20", 4.0)] {
            let mouse = personal(&format!("[Controls]\nfMouseSensitivity={value}\nbInvertYValues=0"), base);
            assert_eq!(mouse.motion(1.0, 1.0), (ratio, ratio));
        }
    }

    #[test]
    fn pad_keeps_its_own_gauges_and_requires_an_explicit_trigger_choice() {
        let base = Controls::default();
        assert!(!base.pad.adaptive);
        let ini = "[Controls]\nfPadSpeed=NaN\nfPadRumble=-1\nfPadDeadZone=1\nbPadAdaptiveTriggers=2";
        let values = personal(ini, base);
        assert_eq!(values.pad, Gamepad { dead_zone: 0.5, rumble: 0.0, ..base.pad });
        let pad = Gamepad { speed: 0.3, dead_zone: 0.25, rumble: 0.85, adaptive: true, ..base.pad };
        let saved = updated("[Controls]\nfVendor=17\n", Controls { pad, ..base });
        assert!(saved.contains("fVendor=17"));
        assert_eq!(personal(&saved, base).pad, pad);
        assert_eq!(values.motion(1.0, -1.0), (1.0, -1.0));
    }

    #[test]
    fn old_profiles_keep_their_bindings_and_each_layout_survives_a_restart() {
        let mut settings = Controls::default();
        assert_eq!(settings.pad.layout, Layout::Vegas);
        assert!(!settings.pad.toggle_aim);
        for layout in Layout::ALL {
            settings.pad.layout = layout;
            settings.pad.toggle_aim = true;
            let saved = updated("[Controls]\nfVendor=17\n", settings);
            assert_eq!(personal(&saved, Controls::default()), settings);
            for value in ["4", "99", "-1", "x"] {
                let ini = format!("[Controls]\niPadLayout={value}\nbPadToggleAim={value}");
                assert_eq!(personal(&ini, settings), settings);
            }
        }
    }

    #[test]
    fn every_stop_survives_a_round_trip_through_the_ini() {
        let mut mouse = Controls::default();
        for tick in 0..=20 {
            mouse.set_position(tick as f32 / 20.0);
            mouse.invert_y = tick % 2 != 0;
            let ini = updated("[Audio]\nfMouseSensitivity=0.1\n", mouse);
            assert!(ini.starts_with("[Audio]\nfMouseSensitivity=0.1\n[Controls]\n"));
            let loaded = personal(&ini, Controls::default());
            assert_eq!(loaded, mouse);
            assert_eq!((loaded.position() * 20.0).round() as usize, tick);
        }
    }
}
