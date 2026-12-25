//! Les ordres que l'histoire donne aux gens.
//!
//! Un script impose un paquet à quelqu'un (`AddScriptPackage`, 1 127 fois dans le jeu) : va au camp,
//! suis-moi, viens lui parler. L'ordre passe devant son emploi du temps, survit à la sauvegarde, et
//! cesse quand il est rempli ou quand un script le retire. Ces ordres étaient reconnus et perdus : le
//! personnage se contentait de relire ses propres paquets, où l'ordre ne figure pas.
//!
//! Le reste de ses paquets passe par `App::choose_package`, qui demande ici d'abord.

use crate::App;
use crate::formats::esm::{self, Place, Standing, package};
use crate::game::people::{Errand, Habit};
use crate::play::Directed;

/// À cette distance de celui qu'on suit, on s'arrête : deux pas.
pub(crate) const HEEL: f32 = 170.0;
/// Celui qu'on suit doit avoir bougé d'autant pour qu'on refasse le chemin.
const STRIDE: f32 = 96.0;
/// Le plus petit rayon où vaquer : celui des habitants, voir `render::world::day_of`.
const ROOM: f32 = 512.0;

impl App {
    /// Celui-ci obéit-il à un ordre, ou un script le retient-il ? Rend `true` si son emploi du temps n'a
    /// rien à dire.
    pub(crate) fn obey(&mut self, actor: u32) -> bool {
        let machine = &mut self.scene.machine;
        if machine.is_restrained(actor) {
            if self.held.insert(actor, 0) != Some(0) {
                self.directed.remove(&actor);
                if let Some(cast) = self.scene.cast_here() {
                    cast.direct(actor, None);
                }
            }
            return true;
        }
        let contents = self.scene.contents.clone();
        let player = machine.player_form();
        // Un ordre a ses conditions comme un autre paquet : tant qu'elles ne tiennent pas, il attend.
        let order = machine.order_of(actor).filter(|order| {
            contents.packages.contains_key(order)
                && contents.package_conditions.get(order).is_none_or(|c| machine.holds(c, actor, player))
        });
        let Some(order) = order else {
            // Relevé : il reprend sa journée là où elle en est.
            if self.held.remove(&actor).is_some() {
                self.directed.remove(&actor);
                self.greeted.remove(&actor);
                if let Some(cast) = self.scene.cast_here() {
                    cast.resume(actor);
                }
            }
            return false;
        };
        let started = self.held.get(&actor) == Some(&order)
            && (self.directed.get(&actor).is_some_and(|d| d.package == order) || self.is_leaving(actor));
        if !started {
            self.held.insert(actor, order);
            self.carry_out(actor, order);
        }
        true
    }

    fn carry_out(&mut self, actor: u32, order: u32) {
        let contents = self.scene.contents.clone();
        let pack = contents.packages[&order];
        println!("[Ordre] 0x{actor:08X} : 0x{order:08X} ({}).", pack.kind_str());
        let target = match pack.place {
            Place::Reference(form) => form,
            Place::Linked => contents.links.get(&actor).copied().unwrap_or(0),
            _ => 0,
        };
        // Le but est ailleurs : il s'y rend par la porte.
        if let Some(to) = self.elsewhere(actor, target) {
            return self.leave_for(actor, order, to);
        }
        if self.scene.machine.furniture_of(actor) != 0 {
            self.scene.machine.sit(actor, 0);
        }
        self.scene.machine.set_package(actor, order);
        let here = self.position_of(actor);
        let goal = match pack.place {
            Place::Mark => contents.places.get(&actor).filter(|at| at.place == self.scene.here).map(|at| at.position),
            Place::Current => here,
            _ => self.position_of(target),
        };
        let mut directed = Directed {
            package: order,
            goal: [f32::NAN; 3],
            target,
            furniture: self.base_kind(target) == Some(*b"FURN"),
            talk: self.should_greet(actor, order, pack.kind),
            address: pack.address,
            leader: 0,
            arrived: true,
        };
        let mut errand = Errand::Still;
        match pack.kind {
            package::FOLLOW | package::ACCOMPANY => directed.leader = pack.leader,
            // Sans lieu, il vient jusqu'à celui à qui il doit parler.
            package::DIALOGUE if goal.is_none() => {
                directed.leader = pack.address.map_or(self.scene.machine.player_form(), |a| a.to);
            }
            package::PATROL => {
                let (markers, loops) = esm::route_from(target, |form| {
                    Some((self.position_of(form)?, contents.links.get(&form).copied().unwrap_or(0)))
                });
                if let Some(&last) = markers.last() {
                    if !loops {
                        (directed.goal, directed.arrived, directed.furniture) = (last, false, false);
                    }
                    errand = Errand::Patrol { markers, next: 0, forward: true, loops };
                }
            }
            package::SANDBOX | package::WANDER | package::EAT | package::SLEEP if !directed.furniture => {
                let habit = match pack.kind {
                    package::EAT => Habit::Eat,
                    package::SLEEP => Habit::Sleep,
                    _ => Habit::Free,
                };
                if let Some(home) = goal.or(here) {
                    errand = Errand::Sandbox { home, radius: pack.radius.max(ROOM), habit };
                }
            }
            _ => {
                if let Some(goal) = goal {
                    (directed.goal, directed.arrived) = (goal, false);
                }
            }
        }
        // Un voyage sans but qu'on sache trouver est un voyage fini : l'histoire attend derrière.
        let lost = pack.kind == package::TRAVEL && directed.arrived;
        if let Some(cast) = self.scene.cast_here() {
            match errand {
                Errand::Still => _ = cast.direct(actor, (!directed.arrived).then_some(directed.goal)),
                errand => cast.occupy(actor, errand),
            }
        }
        self.directed.insert(actor, directed);
        self.tick_followers();
        if lost {
            self.scene.machine.fulfil(actor, order);
        }
    }

    /// Le lieu du but, s'il n'est pas ici et si son corps peut y paraître.
    fn elsewhere(&self, actor: u32, target: u32) -> Option<Standing> {
        let to = self.scene.machine.whereabouts(target)?;
        (to.place != self.scene.here && self.may_live(actor, to.place)).then_some(to)
    }

    fn may_live(&self, actor: u32, place: u32) -> bool {
        let contents = &self.scene.contents;
        // Son corps peut entrer dans tout lieu déjà monté : voir `render::guests`.
        contents.places.get(&actor).is_some_and(|home| home.place == place)
            || self.scene.machine.is_teammate(actor)
            || contents.travellers.get(&place).is_some_and(|list| list.iter().any(|r| r.form_id == actor))
    }

    /// Quelqu'un d'un autre lieu a reçu un ordre : personne ne le voit partir, mais il peut entrer ici.
    pub(crate) fn summon(&mut self, actor: u32) {
        let machine = &mut self.scene.machine;
        let Some(order) = machine.order_of(actor) else { return };
        if !machine.is_present(actor) || machine.is_dead(actor) || machine.is_restrained(actor) {
            return;
        }
        let contents = self.scene.contents.clone();
        let Some(pack) = contents.packages.get(&order).filter(|p| p.kind == package::TRAVEL) else { return };
        let Place::Reference(target) = pack.place else { return };
        let player = machine.player_form();
        if contents.package_conditions.get(&order).is_some_and(|c| !machine.holds(c, actor, player)) {
            return;
        }
        let (Some(from), Some(to)) = (machine.whereabouts(actor), machine.whereabouts(target)) else { return };
        if from.place != to.place && !self.may_live(actor, to.place) {
            return;
        }
        println!("[Ordre] 0x{actor:08X} : 0x{order:08X}, hors de vue.");
        self.scene.machine.set_package(actor, order);
        self.arrive_from(actor, order, from, to);
    }

    /// Ceux qui suivent quelqu'un, ou viennent lui parler, refont leur chemin quand il a bougé.
    pub(crate) fn tick_followers(&mut self) {
        let player = self.scene.machine.player_form();
        let feet = self.player.feet;
        let followers: Vec<(u32, u32, [f32; 3])> =
            self.directed.iter().filter(|(_, d)| d.leader != 0 && !(d.leader == player && self.heels(d.package))).map(|(&who, d)| (who, d.leader, d.goal)).collect();
        if followers.is_empty() {
            return;
        }
        let residents = self.residents();
        let find = |form: u32| residents.iter().find(|(r, _)| *r == form).map(|&(_, at)| at);
        for (who, leader, goal) in followers {
            let machine = &self.scene.machine;
            if !machine.can_act(who) || machine.is_dead(who) || machine.combat_target(who).is_some() {
                continue;
            }
            let led = if leader == player { Some(feet) } else { find(leader) };
            let (Some(at), Some(led)) = (find(who), led) else { continue };
            let next = follow(at, led, goal);
            let Some(next) = next else { continue };
            let Some(cast) = self.scene.cast_here() else { return };
            // Sans chemin, il attend : `direct` le poserait d'un coup devant le joueur.
            if next.is_some_and(|to| !cast.leads(who, to)) {
                continue;
            }
            cast.direct(who, next);
            if let Some(directed) = self.directed.get_mut(&who) {
                directed.goal = next.unwrap_or([f32::NAN; 3]);
            }
        }
    }
}

/// Ce que fait un suiveur : `None` s'il continue, `Some(None)` s'il s'arrête, sinon où il va.
fn follow(at: [f32; 3], leader: [f32; 3], goal: [f32; 3]) -> Option<Option<[f32; 3]>> {
    let flat = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let walking = !goal[0].is_nan();
    match flat(at, leader) <= HEEL {
        true => walking.then_some(None),
        false => (!walking || flat(goal, leader) > STRIDE).then_some(Some(leader)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_follower_stops_at_two_steps_and_only_replans_when_it_matters() {
        let still = [f32::NAN; 3];
        assert_eq!(follow([0.; 3], [100., 0., 0.], still), None, "déjà là");
        assert_eq!(follow([0.; 3], [500., 0., 0.], still), Some(Some([500., 0., 0.])));
        assert_eq!(follow([0.; 3], [540., 0., 0.], [500., 0., 0.]), None, "il y va déjà");
        assert_eq!(follow([0.; 3], [700., 0., 0.], [500., 0., 0.]), Some(Some([700., 0., 0.])));
        assert_eq!(follow([600., 0., 0.], [700., 0., 0.], [700., 0., 0.]), Some(None), "il s'arrête");
    }
}
