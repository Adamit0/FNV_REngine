//! Le réveil chez Doc Mitchell, tant que le joueur n'a pas quitté son lit.
//!
//! La quête `VCG01` du plugin joue la scène elle-même. Son étape 0 retire les commandes au joueur —
//! sauf le regard —, pose un flash blanc sur l'image et confie son corps à un paquet d'IA ; sa
//! minuterie fait parler Doc, demande le nom, ouvre le Reflectron, et ce n'est qu'à l'étape 55
//! qu'`EnablePlayerControls` rend les jambes au joueur.
//!
//! Le corps qu'elle anime est celui de [`gesture::Body`](super::gesture::Body) : allongé au
//! marqueur, l'œil à 55 unités du sol vers le plafond ; assis en cinq secondes ; debout en onze, à
//! 118 unités et exactement au-dessus du marqueur. Il ne reste ici que ce que le moteur ajoute : le
//! regard que la souris écarte un peu de l'animation, et le moment où la scène rend la main.

use crate::formats::esm::EsmContents;
use crate::game::gesture::{Body, View};
use crate::vfs::VirtualFileSystem;

/// De combien la souris écarte le regard de celui de l'animation, à gauche ou à droite puis en haut
/// ou en bas, en radians. De quoi suivre Doc dans la pièce sans se retourner sur l'oreiller.
const GAZE: (f32, f32) = (0.75, 0.45);

/// Au-dessus de quelle hauteur l'œil est celui de quelqu'un d'assis : couché il est à 55 unités du
/// sol, assis à 83.
const UPRIGHT: f32 = 70.0;

/// La hauteur de l'œil assis au bord du lit, mesurée sur l'animation : pour une installation dont
/// les séquences manquent.
const SEATED_EYE: f32 = 83.0;

/// Où la scène se joue, lu dans le plugin.
pub struct Staging {
    pub cell: u32,
    /// Le marqueur du lit (`VCG01PlayerStartMarkerREF`) : l'animation en part et y revient debout.
    pub bed: [f32; 3],
    /// Son lacet, en radians, tel que le plugin l'écrit.
    pub yaw: f32,
    /// La quête qui joue la scène.
    pub quest: u32,
}

impl Staging {
    pub fn find(esm: &EsmContents) -> Option<Self> {
        let id = |name: &str| esm.forms_by_name.get(name).copied();
        let cell = id("gsdocmitchellhouse")?;
        let room = esm.interiors.get(&cell)?;
        let marker = id("vcg01playerstartmarkerref")?;
        let bed = room.references.iter().find(|r| r.form_id == marker)?;
        let doc = id("docmitchellref")?;
        room.actors.iter().find(|r| r.form_id == doc && !r.initially_disabled)?;
        Some(Self { cell, bed: bed.position, yaw: bed.rotation[2], quest: id("vcg01")? })
    }
}

pub struct Wake {
    pub staging: Staging,
    body: Option<Body>,
    /// L'écart que la souris donne au regard : à gauche, et vers le haut.
    gaze: (f32, f32),
    /// Les commandes sont rendues : la scène s'arrête dès que le corps est debout.
    leaving: bool,
    /// Il est redressé : la souris le fait regarder autour de lui, et il peut passer les répliques.
    awake: bool,
}

impl Wake {
    pub fn new(staging: Staging, vfs: &VirtualFileSystem) -> Self {
        let body = Body::new(vfs, staging.bed, staging.yaw);
        // Sans les séquences du jeu, il est assis d'emblée.
        let awake = body.is_none();
        Self { staging, body, gaze: (0.0, 0.0), leaving: false, awake }
    }

    /// `AddScriptPackage` et `RemoveScriptPackage` sur le joueur.
    pub fn follow(&mut self, package: u32, esm: &EsmContents, vfs: &VirtualFileSystem) {
        if let Some(body) = &mut self.body {
            body.follow(package, &esm.gestures, vfs);
        }
    }

    /// Avance l'animation, et rend les bruits qu'elle commande : les draps, le lit qui grince.
    pub fn advance(&mut self, dt: f32, esm: &EsmContents, vfs: &VirtualFileSystem) -> Vec<String> {
        let Some(body) = self.body.as_mut() else { return Vec::new() };
        let sounds = body.advance(dt, &esm.gestures, vfs);
        let upright = body.view().is_some_and(|view| view.eye[2] - self.staging.bed[2] > UPRIGHT);
        self.awake |= upright && body.is_waiting();
        sounds
    }

    /// Le joueur s'est-il redressé ? D'ici là l'animation le tient tout entier : ni la souris, ni
    /// l'envie de passer les répliques n'y changent rien.
    pub fn is_awake(&self) -> bool {
        self.awake
    }

    /// Écarte le regard de celui de l'animation, en radians, une fois redressé.
    pub fn look(&mut self, yaw: f32, pitch: f32) {
        if !self.awake {
            return;
        }
        self.gaze.0 = (self.gaze.0 + yaw).clamp(-GAZE.0, GAZE.0);
        self.gaze.1 = (self.gaze.1 + pitch).clamp(-GAZE.1, GAZE.1);
    }

    /// Les commandes sont rendues. L'animation va à sa fin.
    pub fn leave(&mut self) {
        self.leaving = true;
    }

    /// Le joueur est debout et la quête en a fini avec lui.
    pub fn over(&self) -> bool {
        self.leaving && self.body.as_ref().is_none_or(Body::is_free)
    }

    /// D'où il regarde.
    pub fn view(&self) -> View {
        let still = || {
            let [x, y, z] = self.staging.bed;
            let (sin, cos) = self.staging.yaw.sin_cos();
            View { eye: [x, y, z + SEATED_EYE], forward: [sin, cos, 0.0], up: [0.0, 0.0, 1.0] }
        };
        let view = self.body.as_ref().and_then(Body::view).unwrap_or_else(still);
        view.turned(self.gaze.0, self.gaze.1)
    }

    /// Où en est l'animation, pour la sauvegarde.
    pub fn pose(&self) -> (u32, u32, f32) {
        self.body.as_ref().map_or((0, 0, 0.0), Body::state)
    }

    /// Reprend une scène enregistrée. Une partie d'avant les animations n'en dit rien : le joueur
    /// y répondait à une question, donc assis au bord du lit.
    pub fn resume(staging: Staging, pose: (u32, u32, f32), esm: &EsmContents, vfs: &VirtualFileSystem) -> Self {
        let mut wake = Self::new(staging, vfs);
        let seated = esm.forms_by_name.get("vcg01playersection1").copied().unwrap_or(0);
        let idle = esm.gestures.routines.get(&seated).map_or(0, |r| r.change);
        if let Some(body) = &mut wake.body {
            body.restore(if pose.1 == 0 { (seated, idle, 0.0) } else { pose }, &esm.gestures, vfs);
        }
        wake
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
            cell: 1, bed: [0.; 3], yaw: 0., quest: 3,
        }, &Default::default()));
        assert!(app.talk_click());
        assert_eq!(app.hud_state().subtitle.as_deref(), Some("Deux"));
        assert!(app.talk_click());
        assert!(app.hud_state().subtitle.is_none());
        assert!(!app.talk_click());
    }

    #[test]
    fn the_gaze_stays_near_the_animation_and_the_scene_ends_when_asked() {
        let staging = Staging { cell: 1, bed: [10.0, 20.0, 30.0], yaw: std::f32::consts::PI, quest: 3 };
        let mut wake = Wake::new(staging, &Default::default());
        // Sans les fichiers du jeu, l'œil est au bord du lit, tourné comme le marqueur.
        let view = wake.view();
        assert_eq!(view.eye, [10.0, 20.0, 30.0 + SEATED_EYE]);
        assert!((view.yaw() + std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        for _ in 0..50 {
            wake.look(0.1, -0.1);
        }
        let view = wake.view();
        assert!((view.yaw() + std::f32::consts::FRAC_PI_2 - GAZE.0).abs() < 1e-4, "{view:?}");
        assert!((view.pitch() + GAZE.1).abs() < 1e-4, "{view:?}");
        assert!(!wake.over());
        wake.leave();
        assert!(wake.over());
    }

    /// La scène entière, au rythme où la quête la joue : couché, tiré du lit, assis, debout.
    #[test]
    #[ignore = "lit les archives du jeu"]
    fn installed_wake_up_holds_the_player_until_seated() {
        let data = crate::vfs::installed_data();
        let vfs = VirtualFileSystem::mount(data.clone()).unwrap();
        let esm = crate::formats::esm::load(&data.join("FalloutNV.esm")).unwrap();
        let staging = Staging::find(&esm).unwrap();
        let bed = staging.bed;
        let mut wake = Wake::new(staging, &vfs);
        let height = |wake: &Wake| wake.view().eye[2] - bed[2];
        let mut woke = None;
        let mut clock = 0.0;
        for (section, seconds) in [(0, 6.0), (1, 3.25), (1, 6.0)] {
            wake.follow(esm.forms_by_name[&format!("vcg01playersection{section}")], &esm, &vfs);
            for step in 0..(seconds * 20.0) as usize {
                wake.advance(0.05, &esm, &vfs);
                clock += 0.05;
                let before = wake.view().forward;
                wake.look(if step % 2 == 0 { 0.01 } else { -0.01 }, 0.0);
                assert_eq!(before != wake.view().forward, wake.is_awake(), "à {clock:.2} s");
                if wake.is_awake() && woke.is_none() {
                    woke = Some(clock);
                }
            }
            if section == 0 {
                assert!((height(&wake) - 55.0).abs() < 5.0 && wake.view().pitch() > 1.0, "{:?}", wake.view());
            }
        }
        let woke = woke.expect("la souris n'est jamais rendue");
        assert!((8.0..13.0).contains(&woke), "souris rendue à {woke:.2} s");
        println!("souris rendue à {woke:.2} s");
        assert!((height(&wake) - SEATED_EYE).abs() < 4.0, "{:?}", wake.view());
        wake.follow(esm.forms_by_name["vcg01playersection2"], &esm, &vfs);
        for _ in 0..260 {
            wake.advance(0.05, &esm, &vfs);
        }
        wake.leave();
        wake.follow(0, &esm, &vfs);
        let eye = wake.view().eye;
        assert!(wake.over() && (height(&wake) - 118.0).abs() < 2.0, "{:?}", wake.view());
        assert!((eye[0] - bed[0]).hypot(eye[1] - bed[1]) < 6.0, "il finit debout sur le marqueur : {eye:?}");
    }
}
