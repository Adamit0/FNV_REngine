//! Réglages de présentation. La synchronisation concerne la surface de la fenêtre,
//! la cadence limite les images qu'on lui demande, même si la souris bouge.

use crate::formats::ini::Ini;
use crate::preferences::Settings;
use std::time::Duration;

const RATES: &[u32] = &[0, 30, 40, 45, 50, 60, 72, 75, 90, 100, 120, 144, 165, 180, 240, 360];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    pub vsync: bool,
    pub limit: u32,
}

impl Default for Display {
    fn default() -> Self {
        Self { vsync: true, limit: 0 }
    }
}

impl Display {
    /// Zéro laisse la boucle tourner au rythme du pilote.
    pub fn interval(self) -> Option<Duration> {
        (self.limit != 0).then(|| Duration::from_secs_f64(1.0 / self.limit as f64))
    }

    pub fn step(&mut self, direction: i32) {
        // Une limite saisie à la main, par exemple 58, est conservée jusqu'au
        // premier mouvement. Ses voisines sont alors 50 et 60.
        if direction > 0 {
            self.limit = RATES.iter().copied().find(|&n| n > self.limit).unwrap_or(self.limit);
        } else if direction < 0 {
            self.limit = RATES.iter().rev().copied().find(|&n| n < self.limit).unwrap_or(self.limit);
        }
    }

    pub fn at_max(self) -> bool {
        self.limit == RATES[RATES.len() - 1]
    }
}

impl Settings for Display {
    const SECTION: &'static str = "Display";

    fn read(ini: &Ini, mut value: Self) -> Self {
        match ini.get(Self::SECTION, "iPresentInterval") {
            Some("1") => value.vsync = true,
            Some("0") => value.vsync = false,
            _ => {}
        }
        if let Some(n @ (0 | 15..=360)) = ini.get(Self::SECTION, "iFPSLimit").and_then(|s| s.parse().ok()) {
            value.limit = n;
        }
        value
    }

    fn fields(self) -> Vec<(&'static str, String)> {
        vec![("iPresentInterval", u8::from(self.vsync).to_string()), ("iFPSLimit", self.limit.to_string())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::{personal, updated};

    #[test]
    fn each_limit_has_its_own_period_and_survives_reloading() {
        let mut display = Display::default();
        assert!(display.vsync && display.interval().is_none());
        display.step(-1);
        for &rate in &RATES[1..] {
            display.step(1);
            assert_eq!(display.limit, rate);
            assert!((display.interval().unwrap().as_secs_f64() * rate as f64 - 1.0).abs() < 1e-6);
            assert_eq!(personal(&updated("", display), Display::default()), display);
        }
        display.step(1);
        assert!(display.at_max());
        for &rate in RATES.iter().rev().skip(1) {
            display.step(-1);
            assert_eq!(display.limit, rate);
        }
    }

    #[test]
    fn custom_limit_keeps_its_value_until_the_user_steps() {
        let mut display = personal("[Display]\niFPSLimit=58\niPresentInterval=0", Display::default());
        assert!(!display.vsync);
        assert_eq!(display.limit, 58);
        for bad in ["1", "-1", "361", "144.5", "NaN"] {
            let ini = format!("[display]\nifpslimit={bad}\niPresentInterval=non");
            assert_eq!(personal(&ini, display), display);
        }
        let mut other = display;
        display.step(-1);
        other.step(1);
        assert_eq!((display.limit, other.limit), (50, 60));
    }
}
