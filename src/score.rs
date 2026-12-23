//! Ce que la partie dit à la musique et aux ambiances : où l'on est, l'heure, le danger.
//!
//! Le choix des morceaux est dans [`crate::audio::music`], celui des fonds dans
//! [`crate::audio::ambience`]. Ici, on regarde l'instant et on le leur décrit ; on y guette aussi ce
//! qui mérite un son d'interface — une quête qui s'ouvre, un lieu découvert, de l'expérience.

use std::collections::HashMap;

use crate::App;
use crate::audio::desk::{Moment, Tension};
use crate::game::hud::Experience;
use crate::game::menu::Screen;
use crate::game::player::Mode;
use crate::game::script::QuestState;
use crate::stealth::Alert;

/// Le danger ne se mesure pas à chaque image : la liste des habitants d'une ville est longue.
const LOOK_EVERY: f32 = 0.25;

/// Où en sont les choses qui sonnent quand elles changent.
#[derive(Default)]
pub(crate) struct Cues {
    /// `None` au premier regard : une partie chargée n'annonce pas ce qu'elle savait déjà.
    quests: Option<HashMap<u32, Quest>>,
    xp: Option<u32>,
    pipboy: bool,
    look: f32,
    tension: Tension,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Quest {
    shown: usize,
    done: usize,
    completed: bool,
}

/// Le son d'un changement du journal, du plus important au moindre.
fn journal(before: &HashMap<u32, Quest>, now: &HashMap<u32, Quest>) -> Option<&'static str> {
    let mut best = None;
    for (form, quest) in now {
        let old = before.get(form).copied().unwrap_or_default();
        let (rank, sound) = match (old, *quest) {
            (old, quest) if quest.completed && !old.completed => (3, "UIPopUpQuestComplete"),
            (old, quest) if old.shown == 0 && quest.shown > 0 => (2, "UIPopUpQuestNew"),
            (old, quest) if quest.shown > old.shown || quest.done > old.done => (1, "UIQuestUpdate"),
            _ => continue,
        };
        if best.is_none_or(|(top, _)| rank > top) {
            best = Some((rank, sound));
        }
    }
    best.map(|(_, sound)| sound)
}

/// Ce que valent des combats, chacun donné par sa distance et s'il vise le joueur.
///
/// Les combats des autres s'entendent à 500 unités, puis tant qu'on n'en est pas à 2 000
/// (`fCombatMusicNearCombatInnerRadius` et `OuterRadius`).
fn tension(fights: &[(f32, bool)], radii: [f32; 2], already: bool, alert: bool) -> Tension {
    let near = radii[usize::from(already)];
    match fights.iter().any(|&(distance, mine)| mine || distance <= near) {
        true => Tension::Battle,
        false if alert => Tension::Alert,
        false => Tension::Calm,
    }
}

impl App {
    /// Une fois par image, menus compris.
    pub(crate) fn tick_score(&mut self, running: bool, dt: f32) {
        if !self.world_loaded || !matches!(self.menu.screen, Screen::Playing | Screen::Pipboy | Screen::Pause) {
            self.audio.accompany(None, false, dt);
            return;
        }
        self.cues.look -= dt;
        if self.cues.look <= 0.0 {
            self.cues.look = LOOK_EVERY;
            self.cues.tension = self.measure_tension();
            self.ring_cues();
        }

        let indoors = self.scene.relief().is_none();
        let place = if self.scene.here == 0 { self.world_form() } else { self.scene.here };
        let position = match (self.player.mode, &self.renderer) {
            (Mode::God, Some(renderer)) => renderer.camera().position,
            _ => self.player.feet,
        };
        let weather = self.scene.sky.weather();
        let machine = &self.scene.machine;
        let moment = Moment {
            esm: &self.scene.contents,
            place,
            indoors,
            position,
            hour: self.scene.sky.hour(),
            part: self.scene.sky.part_of_day(),
            sky: weather.map_or(0, |w| w.class),
            weather: weather.map_or(&[], |w| &w.sounds),
            tension: self.cues.tension,
            regard: &|faction| machine.regard_of(faction),
            paused: !running,
        };
        let talking = self.voice.is_some() && self.talk_menu_open();
        self.audio.accompany(Some(&moment), talking, dt);
    }

    fn measure_tension(&self) -> Tension {
        // En vol libre, le joueur n'est plus une cible ; mort, il n'entend plus que sa fin.
        if self.player.mode != Mode::FirstPerson || self.character.health <= 0.0 {
            return Tension::Calm;
        }
        let machine = &self.scene.machine;
        let (player, feet) = (machine.player_form(), self.player.feet);
        let esm = &self.scene.contents;
        let radii = [
            esm.setting("fCombatMusicNearCombatInnerRadius", 500.0),
            esm.setting("fCombatMusicNearCombatOuterRadius", 2000.0),
        ];
        let residents = self.residents();
        let far = |at: [f32; 3]| (0..3).map(|k| (at[k] - feet[k]).powi(2)).sum::<f32>().sqrt();
        let fights: Vec<(f32, bool)> = machine
            .fighters()
            .into_iter()
            .filter(|&(actor, _)| machine.can_act(actor))
            .filter_map(|(actor, target)| {
                let &(_, at) = residents.iter().find(|(form, _)| *form == actor)?;
                Some((far(at), target == player))
            })
            .collect();
        // Un ennemi tout proche qui n'a encore rien vu, ou qui cherche.
        let alert = matches!(self.stealth.alert, Alert::Caution | Alert::Danger)
            || residents.iter().any(|&(form, at)| {
                far(at) <= radii[1]
                    && !self.hidden.contains(&form)
                    && machine.can_act(form)
                    && machine.hostile_to_player(form)
            });
        tension(&fights, radii, self.audio.fighting(), alert)
    }

    /// Les sons d'interface que le jeu attache à ce qui arrive au joueur.
    fn ring_cues(&mut self) {
        let esm = &self.scene.contents;
        let named = |(form, state): (&u32, &QuestState)| {
            let quest = esm.quests.get(form).filter(|quest| !quest.name.trim().is_empty())?;
            let shown = quest.objectives.iter().filter(|o| state.objectives_displayed.contains(&o.index)).count();
            let done = quest.objectives.iter().filter(|o| state.objectives_completed.contains(&o.index)).count();
            Some((*form, Quest { shown, done, completed: state.completed }))
        };
        let quests: HashMap<u32, Quest> = self.scene.machine.quests().iter().filter_map(named).collect();
        let sound = self.cues.quests.as_ref().and_then(|before| journal(before, &quests));
        if let Some(sound) = sound {
            self.audio.play_interface(sound);
        }
        self.cues.quests = Some(quests);

        let xp = self.hud_events.xp().map(|Experience { after, .. }| after);
        if let Some(after) = xp
            && self.cues.xp != xp
            // Le son de quête finie couvre celui de l'expérience qu'elle donne.
            && sound != Some("UIPopUpQuestComplete")
        {
            println!("[Audio] Expérience : {after}.");
            self.audio.play_interface("UIPopUpExperienceUp");
        }
        self.cues.xp = xp;

        let pipboy = self.menu.screen == Screen::Pipboy;
        if pipboy != self.cues.pipboy {
            self.audio.play_interface(if pipboy { "UIPipBoyAccessUp" } else { "UIPipBoyAccessDown" });
            self.cues.pipboy = pipboy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fight_nearby_counts_and_carries_further_once_heard() {
        let radii = [500.0, 2000.0];
        assert_eq!(tension(&[], radii, false, false), Tension::Calm);
        assert_eq!(tension(&[(1500.0, false)], radii, false, true), Tension::Alert);
        assert_eq!(tension(&[(1500.0, false)], radii, true, false), Tension::Battle);
        assert_eq!(tension(&[(400.0, false)], radii, false, false), Tension::Battle);
        assert_eq!(tension(&[(3500.0, true)], radii, false, false), Tension::Battle, "celui qui vise le joueur");
    }

    /// De la partie au chef d'orchestre, sans fenêtre ni carte son.
    #[test]
    fn the_game_tells_the_music_where_the_player_is() {
        use crate::formats::esm::soundscape::{Controller, Marker, MediaSet, SetKind};
        use crate::formats::esm::{EsmContents, Worldspace};

        let mut app = App::new(crate::Options::default());
        let mut data = EsmContents::default();
        let editor_id = app.opts.world.worldspace.clone();
        data.worldspaces.push(Worldspace { form_id: 7, editor_id, climate: 0, look: 0, map: None });
        let scape = &mut data.soundscape;
        let position = [70_000.0, 0.0, 0.0];
        scape.markers.insert(7, vec![Marker { form: 1, controller: 2, position, radius: 500.0 }]);
        let town = Controller { editor_id: "Ville".into(), places: vec![3], day: 6.0, night: 23.9, ..Default::default() };
        scape.controllers.insert(2, town);
        let mut set = MediaSet { editor_id: "Guitare".into(), kind: SetKind::Location, ..Default::default() };
        set.files[0] = "guitare.mp3".into();
        (set.enabled, set.bounds[0]) = (1, 100.0);
        scape.sets.insert(3, set);
        app.scene.contents = std::sync::Arc::new(data);
        let (audio, _orders) = crate::Audio::test_output();
        app.audio = audio;
        app.menu.go_to(Screen::Playing);
        app.tick_score(true, 0.1);
        assert!(!app.audio.report().join(" ").contains("Ville"), "aucune partie en cours");
        app.world_loaded = true;
        app.player.feet = [70_100.0, 0.0, 0.0];
        app.player.mode = Mode::FirstPerson;
        app.tick_score(true, 0.1);
        let report = app.audio.report().join(" ");
        assert!(report.contains("Ville") && report.contains("Guitare"), "{report}");
        app.player.feet = [0.0; 3];
        app.tick_score(true, 0.1);
        assert!(!app.audio.report().join(" ").contains("Ville"));
    }

    #[test]
    fn the_journal_rings_once_for_the_most_important_change() {
        let quest = |shown, done, completed| Quest { shown, done, completed };
        let before = HashMap::from([(1, quest(1, 0, false)), (2, quest(2, 1, false))]);
        assert_eq!(journal(&before, &before), None);
        let ring = |changes: &[(u32, Quest)]| {
            let mut now = before.clone();
            now.extend(changes.iter().copied());
            journal(&before, &now)
        };
        assert_eq!(ring(&[(1, quest(2, 0, false))]), Some("UIQuestUpdate"));
        assert_eq!(ring(&[(1, quest(1, 1, false)), (3, quest(1, 0, false))]), Some("UIPopUpQuestNew"));
        assert_eq!(ring(&[(2, quest(2, 2, true)), (3, quest(1, 0, false))]), Some("UIPopUpQuestComplete"));
        assert_eq!(ring(&[(1, quest(0, 0, false))]), None, "une consigne retirée");
    }
}
