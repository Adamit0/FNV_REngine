//! Les habitants se parlent entre eux.
//!
//! De temps en temps, quelqu'un qui n'a rien de pressé va trouver un voisin. Les deux s'arrêtent, se
//! tournent l'un vers l'autre, et se renvoient la parole : un Kings demande « Alors, des projets ? » et
//! l'autre les lui dit ; un chevalier salue son paladin. Ce que l'on se dit est l'affaire de
//! [`Dialogue::chat`](crate::game::dialogue::Dialogue::chat) ; ce module choisit qui, quand, et quand
//! c'est fini.
//!
//! Tout passe avant : le joueur qui aborde l'un des deux, une quête qui fait parler quelqu'un, un combat,
//! une consigne. On se quitte alors au milieu d'un mot.

use std::collections::HashMap;

use crate::App;
use crate::game::people::TALKING;

/// De si loin que l'on puisse lancer la conversation sans que le joueur soit là pour l'entendre, en
/// unités : une quinzaine de mètres, où sa voix s'est perdue aux deux tiers.
pub(crate) const EARSHOT: f32 = 1000.0;
/// Au-delà, il n'entend plus rien (`fDialogMaxDistance`), et la conversation s'arrête.
const OUT_OF_EARSHOT: f32 = 2000.0;
/// Jusqu'où deux personnes se parlent sans bouger : d'un bout à l'autre d'une table. C'est aussi ce qui
/// reste au plus à qui ne peut pas s'approcher davantage.
const ACROSS: f32 = 300.0;
/// Le temps qu'on se donne pour rejoindre l'autre, en secondes : 1 000 unités au pas, et les détours.
const PATIENCE: f32 = 20.0;
/// Deux étages séparent des gens que la distance au sol confondrait.
const SAME_FLOOR: f32 = 100.0;
/// Hauteur des yeux d'un homme debout, pour savoir si un mur sépare les deux.
const EYES: f32 = 110.0;

/// Deux personnes qui se parlent, ou qui vont le faire.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pair {
    /// Celui qui aborde l'autre, et parle le premier.
    first: u32,
    second: u32,
    /// Depuis combien de temps il marche vers lui.
    since: f32,
    talking: bool,
    /// La réplique en cours, pour ne la noter qu'une fois au journal.
    line: u32,
}

#[derive(Default)]
pub(crate) struct Chatter {
    /// Le temps avant que chacun se demande s'il a envie de parler.
    waits: HashMap<u32, f32>,
    pair: Option<Pair>,
}

impl Chatter {
    /// Laisse passer le temps pour les présents, et rend ceux dont c'est le moment. `pause` tire le
    /// temps jusqu'à la prochaine fois.
    fn due(&mut self, present: &[u32], dt: f32, mut pause: impl FnMut() -> f32) -> Vec<u32> {
        self.waits.retain(|who, _| present.contains(who));
        present
            .iter()
            .copied()
            .filter(|&who| {
                let left = self.waits.entry(who).or_insert_with(&mut pause);
                *left -= dt;
                let due = *left <= 0.0;
                if due {
                    *left = pause();
                }
                due
            })
            .collect()
    }
}

fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl App {
    pub(crate) fn tick_chatter(&mut self, dt: f32) {
        if let Some(pair) = self.chatter.pair {
            return self.tick_pair(pair, dt);
        }
        if self.wake.is_some() || self.dialogue.as_ref().is_none_or(|d| d.current.is_some()) {
            return;
        }
        let feet = self.player.feet;
        let around = self.residents();
        let near: Vec<u32> = around.iter().filter(|(_, at)| flat(*at, feet) <= EARSHOT).map(|&(who, _)| who).collect();
        // Trente secondes à une minute entre deux envies, dont trois sur quatre passent.
        let contents = self.scene.contents.clone();
        let min = contents.setting("fAISocialTimerForConversationsMin", 30.0);
        let max = contents.setting("fAISocialTimerForConversationsMax", 60.0);
        let chance = contents.setting("fAISocialchanceForConversation", 25.0);
        let machine = &mut self.scene.machine;
        let due = self.chatter.due(&near, dt, || min + (max - min) * machine.percent() * 0.01);
        for who in due {
            if self.scene.machine.percent() < chance
                && let Some(other) = self.someone_to_talk_to(who, &around)
            {
                self.introduce(who, other);
                return;
            }
        }
    }

    /// Envoie `first` parler à `second`.
    pub(crate) fn introduce(&mut self, first: u32, second: u32) {
        self.break_up();
        self.chatter.pair = Some(Pair { first, second, since: 0.0, talking: false, line: 0 });
    }

    /// La commande `aparte` : la même chose, et où en sont ces deux-là.
    pub(crate) fn introduce_command(&mut self, first: u32, second: u32) -> String {
        self.introduce(first, second);
        let around = self.residents();
        let told = [first, second].map(|who| {
            let Some(&(_, [x, y, z])) = around.iter().find(|(r, _)| *r == who) else { return format!("{who:08X} n'est pas ici") };
            let seated = self.scene.cast().and_then(|cast| cast.seat_of(who)).is_some();
            let place = format!("{who:08X} {} en ({x:.0}, {y:.0}, {z:.0})", if seated { "assis" } else { "debout" });
            if self.can_chat(who) { place } else { format!("{place}, occupé") }
        });
        let goal = around.iter().find(|(r, _)| *r == second).map(|&(_, at)| at);
        let way = goal.is_some_and(|at| self.scene.cast_here().is_some_and(|cast| cast.can_reach(first, at)));
        format!("{} ; {}{}.", told[0], told[1], if way { "" } else { " ; sans chemin de l'un à l'autre" })
    }

    /// Fait taire et sépare ceux qui se parlaient.
    pub(crate) fn break_up(&mut self) {
        let Some(pair) = self.chatter.pair.take() else { return };
        if let Some(dialogue) = self.dialogue.as_mut() {
            dialogue.break_off(&mut self.scene.machine);
        }
        if let Some(cast) = self.scene.cast_here() {
            cast.part(pair.first);
            cast.part(pair.second);
        }
    }

    fn tick_pair(&mut self, pair: Pair, dt: f32) {
        let Pair { first, second, since, talking, line } = pair;
        let around = self.residents();
        let find = |who| around.iter().find(|(r, _)| *r == who).map(|&(_, at)| at);
        let (Some(a), Some(b)) = (find(first), find(second)) else { return self.break_up() };
        let over = talking && self.dialogue.as_ref().is_none_or(|d| d.aside().is_none());
        if over
            || since > PATIENCE
            || flat(a, self.player.feet).min(flat(b, self.player.feet)) > OUT_OF_EARSHOT
            || !self.can_chat(first)
            || !self.can_chat(second)
        {
            return self.break_up();
        }
        let Some(cast) = self.scene.cast_here() else { return };
        // Les deux, à chaque image : on s'arrête pour qui vient à soi.
        let ready = [cast.meet(first, second, b, true), cast.meet(second, first, a, false)] == [true; 2];
        if talking {
            if let Some(said) = self.dialogue.as_ref().and_then(|d| d.utterance()).filter(|said| said.info != line) {
                let text = self.dialogue.as_ref().and_then(|d| d.subtitle()).map_or("", |s| s.1);
                println!("[Aparté] {:08X} à {:08X} : {text}", said.speaker, said.target);
                self.chatter.pair = Some(Pair { line: said.info, ..pair });
            }
            return;
        }
        self.chatter.pair = Some(Pair { since: since + dt, ..pair });
        if !ready || flat(a, b) > ACROSS {
            return;
        }
        // Quelqu'un parle déjà : on attend qu'il ait fini.
        let (Some(dialogue), Some(vfs)) = (self.dialogue.as_mut().filter(|d| d.current.is_none()), self.vfs.clone()) else { return };
        let contents = self.scene.contents.clone();
        if dialogue.chat(first, second, &contents, &mut self.scene.machine, &vfs) {
            self.chatter.pair = Some(Pair { talking: true, ..pair });
            self.after_talk(false);
        } else {
            self.break_up();
        }
    }

    /// Le voisin le plus proche de `who` à qui il pourrait parler.
    fn someone_to_talk_to(&mut self, who: u32, around: &[(u32, [f32; 3])]) -> Option<u32> {
        if !self.can_chat(who) {
            return None;
        }
        let (_, from) = *around.iter().find(|(r, _)| *r == who)?;
        // Le plugin ne donne ce rayon que pour l'intérieur. Celui du dehors est dans l'exécutable : on
        // garde le même.
        let radius = self.scene.contents.setting("fAISocialRadiusToTriggerConversationInterior", 1000.0);
        let mut others: Vec<(u32, [f32; 3])> = around
            .iter()
            .copied()
            .filter(|&(other, at)| {
                other != who
                    && flat(from, at) <= radius
                    && (from[2] - at[2]).abs() <= SAME_FLOOR
                    && !self.scene.machine.at_odds(who, other)
                    && self.can_chat(other)
            })
            .collect();
        others.sort_by(|a, b| flat(from, a.1).total_cmp(&flat(from, b.1)));
        others.into_iter().find(|&(_, at)| {
            self.sees(from, at) && (flat(from, at) <= ACROSS || self.scene.cast_here().is_some_and(|cast| cast.can_reach(who, at)))
        }).map(|(other, _)| other)
    }

    /// Il est là, en état de parler, et rien ne l'occupe.
    fn can_chat(&self, who: u32) -> bool {
        let machine = &self.scene.machine;
        machine.can_act(who)
            && !self.hidden.contains(&who)
            && machine.combat_target(who).is_none()
            // Un gecko n'a pas de voix.
            && machine.facts_of(who).is_some_and(|facts| facts.voice != 0)
            && self.directed.get(&who).is_none_or(|d| !d.will_talk() && !d.on_the_way())
            && self.scene.contents.packages.get(&machine.package_of(who)).is_none_or(|pack| pack.sociable)
            && self.scene.cast().is_some_and(|cast| !cast.is_asleep(who) && !cast.gazing(who))
    }

    /// Aucun mur entre ces deux-là.
    fn sees(&self, from: [f32; 3], to: [f32; 3]) -> bool {
        let (from, to) = ([from[0], from[1], from[2] + EYES], [to[0], to[1], to[2] + EYES]);
        let way: [f32; 3] = std::array::from_fn(|i| to[i] - from[i]);
        let far = way.iter().map(|v| v * v).sum::<f32>().sqrt();
        far < 1.0 || self.scene.solid().ray(from, way.map(|v| v / far), far).is_none_or(|hit| hit >= far - TALKING * 0.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_neighbour_has_an_urge_to_talk_in_turn() {
        let mut chatter = Chatter::default();
        let mut pauses = [30.0, 45.0, 60.0].into_iter().cycle();
        let mut due = |chatter: &mut Chatter, present: &[u32], dt| chatter.due(present, dt, || pauses.next().unwrap());
        assert!(due(&mut chatter, &[1, 2], 29.0).is_empty());
        assert_eq!(due(&mut chatter, &[1, 2], 2.0), [1]);
        // Le second s'est éloigné : il repart de zéro en revenant.
        assert!(due(&mut chatter, &[1], 1.0).is_empty());
        assert!(!chatter.waits.contains_key(&2));
    }

    #[test]
    fn a_chat_yields_to_a_missing_partner() {
        let mut app = App::new(crate::Options::default());
        app.introduce(1, 2);
        assert!(app.chatter.pair.is_some());
        // Personne de ce nom ici : le lieu a changé, ou l'un des deux a disparu.
        app.tick_chatter(0.1);
        assert_eq!(app.chatter.pair, None);
    }
}
