//! Les mots lancés au joueur qui passe : « Salut. », « Ne pointe pas ça n'importe où ! ».
//!
//! Le sujet `HELLO` en porte 1 074, choisis comme toute réplique par la voix, la faction, le lieu
//! et l'avancée des quêtes. Rien ne s'ouvre : la phrase se dit en sous-titre, avec sa voix, ses
//! lèvres et son geste, et le joueur garde la main.
//!
//! Les habitants ne se saluent pas encore entre eux. 837 de ces répliques ne précisent pas à qui
//! elles parlent, et presque toutes s'adressent au joueur.

use std::collections::HashMap;

use crate::App;

/// À quelle distance on lance un mot à quelqu'un, en unités : deux mètres (`fAIMinGreetingDistance`).
const NEAR: f32 = 150.0;
/// Il faut s'être éloigné d'autant pour être salué de nouveau : tourner autour de quelqu'un n'est
/// pas le croiser deux fois.
const GONE: f32 = 600.0;
/// Entre deux mots de la même personne, en secondes (`fIdleChatterCommentTimerMax`).
const AGAIN: f32 = 60.0;
/// Entre deux mots de deux personnes : une salle entière ne salue pas en chœur.
const BREATH: f32 = 6.0;
/// Deux étages séparent des gens que la distance au sol confondrait.
const SAME_FLOOR: f32 = 100.0;

#[derive(Default)]
pub(crate) struct Passing {
    /// Ceux qu'on a croisés, et le temps avant qu'ils aient de nouveau quelque chose à dire.
    met: HashMap<u32, f32>,
    /// Le silence qui suit une phrase.
    quiet: f32,
}

impl Passing {
    /// Laisse passer le temps, et oublie ceux dont le joueur s'est éloigné.
    fn advance(&mut self, dt: f32, far: impl Fn(u32) -> bool) {
        self.quiet = (self.quiet - dt).max(0.0);
        self.met.retain(|&who, left| {
            *left = (*left - dt).max(0.0);
            *left > 0.0 || !far(who)
        });
    }
}

fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl App {
    pub(crate) fn tick_passing(&mut self, dt: f32) {
        // Une scène de quête en cours a priorité sur les politesses.
        if self.wake.is_some() || self.talk_menu_open() || !self.in_control() {
            return;
        }
        let residents = self.residents();
        let feet = self.player.feet;
        self.passing.advance(dt, |who| residents.iter().find(|(r, _)| *r == who).is_none_or(|&(_, at)| flat(at, feet) > GONE));
        if self.passing.quiet > 0.0 || self.dialogue.as_ref().is_none_or(|d| d.current.is_some()) {
            return;
        }
        let near = residents
            .iter()
            .filter(|&&(who, at)| {
                flat(at, feet) <= NEAR && (at[2] - feet[2]).abs() <= SAME_FLOOR && !self.passing.met.contains_key(&who)
            })
            .min_by(|a, b| flat(a.1, feet).total_cmp(&flat(b.1, feet)));
        let Some(&(who, _)) = near else { return };
        // Qu'il ait quelque chose à dire ou non, on ne le redemande pas à chaque image.
        self.passing.met.insert(who, AGAIN);
        let machine = &self.scene.machine;
        let busy = self.hidden.contains(&who)
            || !machine.can_act(who)
            || machine.combat_target(who).is_some()
            || machine.hostile_to_player(who)
            // Celui qui vient de lui-même engager la conversation la commencera par sa salutation.
            || self.directed.get(&who).is_some_and(|d| d.will_talk())
            // Seul qui voit passer quelqu'un lui parle : ni un dormeur, ni celui qui tourne le dos.
            || !self.onlookers().contains(&who);
        if busy {
            return;
        }
        let Some(vfs) = self.vfs.clone() else { return };
        let contents = self.scene.contents.clone();
        let player = self.scene.machine.player_form();
        if self.dialogue.as_mut().is_some_and(|d| d.hail(who, player, &contents, &mut self.scene.machine, &vfs)) {
            self.passing.quiet = BREATH;
            self.after_talk(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_greeting_per_encounter() {
        let mut passing = Passing { met: HashMap::from([(1, AGAIN), (2, AGAIN)]), quiet: BREATH };
        // Le joueur s'éloigne du second dans la minute : trop tôt pour qu'il le salue encore.
        passing.advance(AGAIN * 0.5, |who| who == 2);
        assert!(passing.met.len() == 2 && passing.quiet == 0.0);
        // Une minute plus tard, le premier est toujours là : ils se sont déjà dit bonjour.
        passing.advance(AGAIN, |who| who == 2);
        assert_eq!(passing.met.keys().copied().collect::<Vec<_>>(), [1]);
    }
}
