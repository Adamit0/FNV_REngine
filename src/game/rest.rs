//! Attendre ou dormir (`sleep_wait_menu.xml`) : d'une heure à vingt-quatre, sur une réglette.
//!
//! Le temps ne saute pas d'un coup. Les heures s'égrènent sous les yeux du joueur, l'horloge avec elles,
//! et l'on peut se raviser en route. Un script peut aussi réveiller le dormeur.

use super::tile::{Placement, SystemColors, TileId, Tiles};
use crate::formats::esm::EsmContents;
use crate::render::ui::{DrawList, Rect};

pub const START: usize = 100;
pub const CANCEL: usize = 101;
const METER: usize = 102;

/// Le temps qu'une heure met à passer, en secondes.
const BEAT: f32 = 0.2;

pub struct Rest {
    /// Le lit, ou zéro.
    pub bed: u32,
    pub asleep: bool,
    pub hours: u32,
    /// Combien il en reste, une fois le bouton pressé.
    left: Option<u32>,
    beat: f32,
    /// Les heures passées : dormir ne serait-ce qu'une heure repose.
    pub spent: u32,
    meter: Rect,
}

impl Rest {
    pub fn new(bed: u32, asleep: bool) -> Self {
        // Le jeu propose une heure d'attente, et une nuit de sommeil n'est pas plus courte à demander.
        Self { bed, asleep, hours: 1, left: None, beat: 0.0, spent: 0, meter: Rect::new(0.0, 0.0, 0.0, 0.0) }
    }

    pub fn running(&self) -> bool {
        self.left.is_some()
    }

    pub fn adjust(&mut self, by: i32) {
        if !self.running() {
            self.hours = (self.hours as i32 + by).clamp(1, 24) as u32;
        }
    }

    /// La réglette sous la souris.
    pub fn slide(&mut self, x: f32) {
        if !self.running() && self.meter.width > 0.0 {
            let along = ((x - self.meter.x) / self.meter.width).clamp(0.0, 1.0);
            self.hours = 1 + (along * 23.0).round() as u32;
        }
    }

    pub fn start(&mut self) {
        self.left.get_or_insert(self.hours);
    }

    /// Une image passe. Rend `true` quand une heure de jeu vient de s'écouler.
    pub fn tick(&mut self, dt: f32) -> bool {
        let Some(left) = self.left.as_mut().filter(|left| **left > 0) else { return false };
        self.beat += dt;
        if self.beat < BEAT {
            return false;
        }
        self.beat -= BEAT;
        *left -= 1;
        self.spent += 1;
        true
    }

    pub fn over(&self) -> bool {
        self.left == Some(0)
    }
}

pub struct Panel {
    root: TileId,
    question: TileId,
    hours: TileId,
    time: TileId,
    bar: TileId,
    start: TileId,
    cancel: TileId,
}

impl Panel {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let root = tiles.load_menu("sleep_wait_menu.xml")?;
        let find = |name: &str| tiles.find(root, name);
        Some(Self {
            question: find("SWM_HowManyText")?,
            hours: find("SWM_HoursChosen")?,
            time: find("SWM_CurrentTime")?,
            bar: find("SWM_Scrollbar")?,
            start: find("SWM_WaitButton")?,
            cancel: find("SWM_CancelButton")?,
            root,
        })
    }

    pub fn draw(
        &self, tiles: &mut Tiles, list: &mut DrawList, colors: &SystemColors, esm: &EsmContents, rest: &mut Rest, days: f32,
    ) -> Vec<(Rect, usize)> {
        let verb = match rest.asleep {
            true => esm.text("sSleep", "dormir"),
            false => esm.text("sWait", "attendre"),
        };
        tiles.set(self.question, "string", format!("{} {verb} ?", esm.text("sHowManyWait", "Combien de temps voulez-vous")));
        let hours = rest.left.unwrap_or(rest.hours);
        let unit = if hours > 1 { esm.text("sHours", "heures") } else { esm.text("sHour", "heure") };
        tiles.set(self.hours, "string", format!("{hours} {unit}"));
        tiles.set(self.time, "string", moment(esm, days));
        tiles.set(self.bar, "_current_value", hours.max(1) as f32 - 1.0);
        tiles.set(self.start, "string", capital(verb));
        tiles.set(self.start, "visible", !rest.running());
        let hot = tiles.draw(self.root, list, colors, Placement::default());
        let targets = [(self.start, START), (self.cancel, CANCEL), (self.bar, METER)];
        let mut hits: Vec<(Rect, usize)> =
            hot.iter().filter_map(|spot| Some((spot.rect, targets.iter().find(|(tile, _)| *tile == spot.tile)?.1))).collect();
        if let Some(&(rect, _)) = hits.iter().find(|(_, hit)| *hit == METER) {
            rest.meter = rect;
        }
        hits.retain(|&(_, hit)| hit != METER);
        hits
    }
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

/// « Lundi, 9:30 ». Le premier jour du calendrier est un dimanche, comme pour `GetDayOfWeek`.
fn moment(esm: &EsmContents, days: f32) -> String {
    const DAYS: [(&str, &str); 7] = [
        ("sDaySunday", "Dimanche"), ("sDayMonday", "Lundi"), ("sDayTuesday", "Mardi"), ("sDayWednesday", "Mercredi"),
        ("sDayThursday", "Jeudi"), ("sDayFriday", "Vendredi"), ("sDaySaturday", "Samedi"),
    ];
    let (key, usual) = DAYS[days.max(0.0) as usize % 7];
    let minutes = (days.fract() * 24.0 * 60.0).round() as u32 % (24 * 60);
    format!("{}, {}:{:02}", esm.text(key, usual), minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hours_go_by_one_at_a_time_and_can_be_cut_short() {
        let mut rest = Rest::new(0, false);
        rest.adjust(-5);
        assert_eq!(rest.hours, 1);
        rest.adjust(2);
        assert!(!rest.tick(1.0), "rien ne passe avant d'avoir confirmé");
        rest.start();
        rest.adjust(5);
        assert_eq!(rest.hours, 3, "on ne change plus d'avis en route");
        let passed = (0..100).filter(|_| rest.tick(0.05)).count();
        assert_eq!((passed, rest.spent), (3, 3));
        assert!(rest.over());
    }

    #[test]
    fn the_slider_covers_a_whole_day() {
        let mut rest = Rest::new(0, true);
        rest.meter = Rect::new(100.0, 0.0, 230.0, 10.0);
        for (x, hours) in [(0.0, 1), (100.0, 1), (110.0, 2), (330.0, 24), (900.0, 24)] {
            rest.slide(x);
            assert_eq!(rest.hours, hours, "{x}");
        }
    }

    #[test]
    fn the_clock_reads_like_the_game() {
        let esm = EsmContents::default();
        assert_eq!(moment(&esm, 1.0 + 9.5 / 24.0), "Lundi, 9:30");
        assert_eq!(moment(&esm, 0.0), "Dimanche, 0:00");
    }
}
