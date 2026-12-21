//! Le réveil chez Doc Mitchell, tant que le joueur est au lit.
//!
//! Ce que la scène *raconte* n'est plus ici : la quête `VCG01` du plugin la joue elle-même. Son
//! étape 0 retire les commandes au joueur — sauf le regard —, sa minuterie fait parler Doc
//! (`DocMitchellREF.SayTo player VCG01Intro`), demande le nom (`GetPlayerName`), le sexe
//! (`ShowMessage VCG01ChooseSexMessage`), ouvre le Reflectron, et ce n'est qu'à l'étape 55 que
//! `EnablePlayerControls` rend les jambes au joueur.
//!
//! Il ne reste au moteur que ce que le jeu fait par une animation du joueur, que nous n'avons
//! pas : l'œil posé sur l'oreiller, qui se redresse en un peu plus d'une seconde et demie, tourné
//! vers Doc, au sortir d'un fondu au noir. Le regard reste libre ensuite, comme dans le jeu.

use crate::formats::esm::EsmContents;
use crate::render::ui::{self, Color, DrawList, Rect};

/// Durée du redressement et du fondu, en secondes : la minuterie de l'étape 0 en laisse 0,2,
/// celle de l'étape 1 encore 2,8 avant la première réplique — on est assis avant qu'il parle.
pub const OPENING: f32 = 1.6;

/// Où la scène se joue, lu dans le plugin.
pub struct Staging {
    pub cell: u32,
    /// Le marqueur au pied du lit, où le joueur se tiendra debout.
    pub bedside: [f32; 3],
    /// Le marqueur du lit (`VCG01PlayerStartMarkerREF`), où il se réveille.
    bed: [f32; 3],
    /// La référence de Doc, que la caméra regarde.
    pub doc: u32,
    doc_mark: [f32; 3],
    /// La quête qui joue la scène.
    pub quest: u32,
}

impl Staging {
    pub fn find(esm: &EsmContents) -> Option<Self> {
        let id = |name: &str| esm.forms_by_name.get(name).copied();
        let cell = id("gsdocmitchellhouse")?;
        let room = esm.interiors.get(&cell)?;
        let marker = |name: &str| {
            let form = id(name)?;
            room.references.iter().find(|r| r.form_id == form).map(|r| r.position)
        };
        let doc = id("docmitchellref")?;
        let doc_mark = room.actors.iter().find(|r| r.form_id == doc && !r.initially_disabled)?.position;
        Some(Self {
            cell,
            bedside: marker("gsdocmitchellbesidemarker")?,
            bed: marker("vcg01playerstartmarkerref")?,
            doc,
            doc_mark,
            quest: id("vcg01")?,
        })
    }
}

pub struct Wake {
    pub staging: Staging,
    elapsed: f32,
}

impl Wake {
    pub fn new(staging: Staging) -> Self {
        Self { staging, elapsed: 0.0 }
    }

    /// Les menus sauvegardés ont lieu après le redressement. Ne pas rejouer
    /// le fondu ni reprendre le contrôle du regard au chargement.
    pub fn resume(staging: Staging) -> Self {
        Self { staging, elapsed: OPENING }
    }

    pub fn advance(&mut self, dt: f32) {
        self.elapsed += dt;
    }

    /// Le redressement est fini : le regard appartient au joueur.
    pub fn risen(&self) -> bool {
        self.elapsed >= OPENING
    }

    /// L'œil, et tant qu'il se redresse, l'orientation : tourné vers Doc, de la tête qui
    /// regarde le plafond (65°) jusqu'au visage, même si Doc est assis.
    pub fn camera(&self, eye_height: f32, head: Option<[f32; 3]>) -> ([f32; 3], Option<(f32, f32)>) {
        let t = (self.elapsed / OPENING).min(1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        let mut eye = self.staging.bed;
        eye[2] += eye_height * (0.58 + 0.29 * eased);
        if self.risen() {
            return (eye, None);
        }
        // Avant la première pose, ou sans squelette, garder la visée du marqueur.
        let [x, y, z] = head.unwrap_or_else(|| {
            let [x, y, z] = self.staging.doc_mark;
            [x, y, z + eye_height * 0.92]
        });
        let (dx, dy) = (x - eye[0], y - eye[1]);
        let yaw = dy.atan2(dx).to_degrees();
        let pitch = (z - eye[2]).atan2(dx.hypot(dy)).to_degrees();
        (eye, Some((yaw, pitch + (65.0 - pitch) * (1.0 - eased))))
    }

    /// Le fondu au noir de l'ouverture, par-dessus tout le reste.
    pub fn draw_fade(&self, list: &mut DrawList, size: (u32, u32)) {
        if self.risen() {
            return;
        }
        let [w, h] = ui::canvas_size(size.0, size.1);
        let opacity = 1.0 - self.elapsed / OPENING;
        list.rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.alpha(opacity));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_skips_one_subtitled_line_only_while_in_bed() {
        use crate::formats::esm::{Info, Topic, dialogue::Response};
        use crate::game::{dialogue::Dialogue, script::Machine};

        let mut app = crate::App::new(crate::Options::default());
        let mut esm = EsmContents::default();
        esm.topics.insert(1, Topic { infos: vec![2], ..Default::default() });
        esm.infos.insert(2, Info {
            topic: 1,
            responses: ["Un", "Deux"].map(|s| Response { text: s.into(), ..Default::default() }).into(),
            ..Default::default()
        });
        app.scene.machine = Machine::load(&esm);
        let player = app.scene.machine.player_form();
        let mut dialogue = Dialogue::new(&esm);
        dialogue.say(player, 1, player);
        app.dialogue = Some(dialogue);
        app.scene.contents = esm.into();
        app.vfs = Some(Default::default());
        app.tick_dialogue(0.0);
        assert!(!app.talk_menu_open());
        assert!(!app.talk_click());
        assert_eq!(app.hud_state().subtitle.as_deref(), Some("Un"));
        app.wake = Some(Wake::new(Staging {
            cell: 1, bedside: [0.; 3], bed: [0.; 3], doc: 2, doc_mark: [0.; 3], quest: 3,
        }));
        assert!(app.talk_click());
        assert_eq!(app.hud_state().subtitle.as_deref(), Some("Deux"));
        assert!(app.talk_click());
        assert!(app.hud_state().subtitle.is_none());
        assert!(!app.talk_click());
    }

    #[test]
    fn waking_up_rises_toward_doc_then_frees_the_gaze() {
        let mut wake = Wake::new(Staging {
            cell: 1,
            bedside: [0.0; 3],
            bed: [0.0; 3],
            doc: 2,
            doc_mark: [0.0, -80.0, 0.0],
            quest: 3,
        });
        let (start, Some((_, up))) = wake.camera(120.0, None) else { panic!() };
        wake.advance(OPENING * 0.99);
        let (_, Some((yaw, pitch))) = wake.camera(120.0, None) else { panic!() };
        assert!(pitch < up);
        assert!((yaw + 90.0).abs() < 0.001);
        // La pose assise déplace le visage de côté et l'abaisse. On ne
        // rajoute pas une taille debout à une position déjà dans le monde.
        let head = [30.0, -40.0, 80.0];
        let (eye, Some((yaw, pitch))) = wake.camera(120.0, Some(head)) else { panic!() };
        assert!((yaw + 53.13).abs() < 0.01);
        assert!((pitch - (head[2] - eye[2]).atan2(50.0).to_degrees()).abs() < 0.05);
        wake.advance(1.0);
        let (end, gaze) = wake.camera(120.0, None);
        assert!(end[2] > start[2] && gaze.is_none() && wake.risen());
        assert!(wake.camera(120.0, Some(head)).1.is_none());
        let resumed = Wake::resume(wake.staging);
        assert_eq!(resumed.camera(120.0, Some(head)), (end, None));
    }
}
