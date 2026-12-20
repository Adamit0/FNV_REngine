//! Début de VCG01. Les marqueurs, les répliques et les voix viennent de l'installation.
//! Les transitions sont locales tant que la VM ne sait pas jouer SayTo et ShowNameMenu.

use std::sync::Arc;

use crate::audio::decode::{self, Clip};
use crate::formats::esm::EsmContents;
use crate::render::ui::{self, Align, Color, Command, DrawList, FontId, Rect};
use crate::vfs::VirtualFileSystem;

// INFO de VCG01Intro, dans l'ordre des appels SayTo, jusqu'aux présentations.
const RESPONSES: [u32; 6] = [0x104bee, 0x104bef, 0x104bf0, 0x104bf1, 0x104bf2, 0x104bf3];
const OPENING: f32 = 1.6;

pub struct Staging {
    pub cell: u32,
    pub bedside: [f32; 3],
    bed: [f32; 3],
    doc: [f32; 3],
    speaker: String,
}

impl Staging {
    pub fn find(esm: &EsmContents) -> Option<Self> {
        let id = |name: &str| esm.forms_by_name.get(name).copied();
        let cell = id("gsdocmitchellhouse")?;
        let room = esm.interiors.get(&cell)?;
        let marker = |name: &str| {
            let form = id(name)?;
            room.references
                .iter()
                .find(|r| r.form_id == form)
                .map(|r| r.position)
        };
        let actor = id("docmitchellref")?;
        let doc = room
            .actors
            .iter()
            .find(|r| r.form_id == actor && !r.initially_disabled)?;
        Some(Self {
            cell,
            bedside: marker("gsdocmitchellbesidemarker")?,
            bed: marker("vcg01playerstartmarkerref")?,
            doc: doc.position,
            speaker: esm
                .names
                .get(&doc.base_id)
                .cloned()
                .unwrap_or_else(|| "Doc Mitchell".into()),
        })
    }
}

struct Line {
    text: String,
    clip: Option<Arc<Clip>>,
}

impl Line {
    fn duration(&self) -> f32 {
        self.clip.as_ref().map_or_else(
            || (self.text.chars().count() as f32 / 15.0).clamp(2.0, 10.0),
            |clip| clip.seconds() + 0.3,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Opening,
    Talking(usize),
    Name,
    Done,
}

pub struct Wake {
    staging: Staging,
    lines: [Line; RESPONSES.len()],
    phase: Phase,
    elapsed: f32,
    name: String,
}

impl Wake {
    pub fn load(staging: Staging, esm: &EsmContents, vfs: &VirtualFileSystem) -> Self {
        let lines = RESPONSES.map(|form| {
            let path = format!(
                r"sound\voice\falloutnv.esm\maleuniquedocmitchell\vcg01_vcg01intro_{form:08x}_1.ogg"
            );
            let clip = vfs
                .read(&path)
                .ok()
                .and_then(|bytes| decode::decode(&bytes));
            let text = esm.intro_lines.get(&form).cloned().unwrap_or_default();
            Line { text, clip }
        });
        println!(
            "[VCG01] {} voix, {} sous-titres pour {} répliques.",
            lines.iter().filter(|l| l.clip.is_some()).count(),
            lines.iter().filter(|l| !l.text.is_empty()).count(),
            lines.len()
        );
        Self {
            staging,
            lines,
            phase: Phase::Opening,
            elapsed: 0.0,
            name: String::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn clip(&self) -> Option<Arc<Clip>> {
        match self.phase {
            Phase::Talking(i) => self.lines[i].clip.clone(),
            _ => None,
        }
    }

    pub fn next(&mut self) {
        self.elapsed = 0.0;
        self.phase = match self.phase {
            Phase::Opening => Phase::Talking(0),
            Phase::Talking(3) => Phase::Name,
            Phase::Talking(i) if i + 1 < self.lines.len() => Phase::Talking(i + 1),
            Phase::Talking(_) | Phase::Done => Phase::Done,
            Phase::Name => Phase::Name,
        };
    }

    pub fn advance(&mut self, dt: f32) {
        self.elapsed += dt;
        loop {
            let duration = match self.phase {
                Phase::Opening => OPENING,
                Phase::Talking(i) => self.lines[i].duration(),
                Phase::Name | Phase::Done => return,
            };
            if self.elapsed < duration {
                return;
            }
            let rest = self.elapsed - duration;
            self.next();
            self.elapsed = rest;
        }
    }

    pub fn type_name(&mut self, text: &str) {
        let free = 24usize.saturating_sub(self.name.chars().count());
        self.name
            .extend(text.chars().filter(|c| !c.is_control()).take(free));
    }

    pub fn erase(&mut self) {
        self.name.pop();
    }

    pub fn confirm(&mut self, player_name: &mut String) {
        if self.phase != Phase::Name {
            return;
        }
        if !self.name.trim().is_empty() {
            *player_name = self.name.trim().to_owned();
        }
        self.phase = Phase::Talking(4);
        self.elapsed = 0.0;
    }

    /// La caméra se redresse sur le lit. La capsule reste sur le sol à côté du lit.
    pub fn camera(&self, eye_height: f32) -> ([f32; 3], f32, f32) {
        let t = match self.phase {
            Phase::Opening => self.elapsed / OPENING,
            _ => 1.0,
        };
        let eased = t * t * (3.0 - 2.0 * t);
        let mut eye = self.staging.bed;
        eye[2] += eye_height * (0.58 + 0.29 * eased);
        let [x, y, z] = self.staging.doc;
        let (dx, dy) = (x - eye[0], y - eye[1]);
        let yaw = dy.atan2(dx).to_degrees();
        let pitch = (z + eye_height * 0.92 - eye[2])
            .atan2(dx.hypot(dy))
            .to_degrees();
        (eye, yaw, pitch + (65.0 - pitch) * (1.0 - eased))
    }

    pub fn draw(&self, list: &mut DrawList, size: (u32, u32), accent: Color, default_name: &str) {
        list.clear();
        let [w, h] = ui::canvas_size(size.0, size.1);
        if self.phase == Phase::Opening {
            let opacity = 1.0 - self.elapsed / OPENING;
            list.rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.alpha(opacity));
            return;
        }
        let width = (w * 0.9).min(1180.0);
        let x = (w - width) * 0.5;
        let top = h - 218.0;
        let row = |offset| Rect::new(x + 20.0, top + offset, width - 40.0, 84.0);
        let (title, body, hint) = match self.phase {
            Phase::Talking(i) => (
                self.staging.speaker.as_str(),
                self.lines[i].text.clone(),
                "[Espace / clic]  Suite       [Échap]  Passer la scène",
            ),
            Phase::Name => (
                "Votre nom",
                if self.name.is_empty() {
                    format!("[{default_name}]")
                } else {
                    format!("{}_", self.name)
                },
                "Saisissez un nom puis appuyez sur Entrée",
            ),
            _ => return,
        };
        list.rect(Rect::new(x, top, width, 182.0), Color::BLACK.alpha(0.76));
        list.rect(Rect::new(x, top, width, 2.0), accent);
        list.text(row(10.0), title, FontId(1), accent, Align::Center);
        list.push(Command::Text {
            rect: row(54.0),
            text: body,
            font: FontId(2),
            color: Color::WHITE,
            align: Align::Center,
            wrap: true,
            scale: 1.0,
        });
        list.push(Command::Text {
            rect: row(142.0),
            text: hint.into(),
            font: FontId(2),
            color: accent,
            align: Align::Center,
            wrap: false,
            scale: 0.8,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silent_scene() -> Wake {
        Wake {
            staging: Staging {
                cell: 1,
                bedside: [0.0; 3],
                bed: [0.0; 3],
                doc: [0.0, -80.0, 0.0],
                speaker: "Médecin".into(),
            },
            lines: RESPONSES.map(|_| Line {
                text: "Bonjour".into(),
                clip: None,
            }),
            phase: Phase::Opening,
            elapsed: 0.0,
            name: String::new(),
        }
    }

    #[test]
    fn waking_up_faces_the_actor_and_waits_for_a_name_even_without_audio() {
        let mut wake = silent_scene();
        let (start, _, up) = wake.camera(120.0);
        wake.advance(OPENING);
        let (end, yaw, pitch) = wake.camera(120.0);
        assert!(end[2] > start[2] && pitch < up);
        assert!((yaw + 90.0).abs() < 0.001);
        assert_eq!(wake.phase(), Phase::Talking(0));
        wake.advance(60.0);
        wake.next();
        assert_eq!(wake.phase(), Phase::Name);
        let mut name = "Le Courrier".to_owned();
        wake.type_name("  Zoé!\n");
        wake.erase();
        wake.confirm(&mut name);
        assert_eq!(name, "Zoé");
        assert_eq!(wake.phase(), Phase::Talking(4));
        wake.advance(60.0);
        assert_eq!(wake.phase(), Phase::Done);
    }

    #[test]
    fn skipping_each_line_does_not_skip_name_entry() {
        let mut wake = silent_scene();
        for i in 0..4 {
            wake.next();
            assert_eq!(wake.phase(), Phase::Talking(i));
        }
        wake.next();
        assert_eq!(wake.phase(), Phase::Name);
        let mut name = "Le Courrier".to_owned();
        wake.type_name("  ");
        wake.confirm(&mut name);
        assert_eq!(name, "Le Courrier");
        wake.next();
        assert_eq!(wake.phase(), Phase::Talking(5));
        wake.next();
        assert_eq!(wake.phase(), Phase::Done);
    }

    #[test]
    fn name_limit_counts_characters() {
        let mut wake = silent_scene();
        wake.advance(100.0);
        wake.type_name(&"É".repeat(30));
        wake.type_name("X");
        assert_eq!(wake.name, "É".repeat(24));
    }
}
