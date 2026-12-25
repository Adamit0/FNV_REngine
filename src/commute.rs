//! Les habitants qui changent de lieu : ils vont à la porte, la franchissent, et sont de l'autre côté.
//!
//! Le paquet du moment dit où l'on est attendu ; quand c'est ailleurs, on s'y rend par les portes que
//! [`crate::formats::esm::commute`] a relevées. Sous les yeux du joueur le trajet se marche. Hors de sa
//! vue il est instantané : à son arrivée, chacun est déjà où l'heure le veut.
//!
//! Un habitant n'est qu'en un seul lieu, celui que la machine à scripts retient ([`Machine::posts`]) et que
//! la partie sauve. Chaque lieu où il peut venir garde un corps à son nom, absent tant qu'il n'y est pas.
//!
//! [`Machine::posts`]: crate::game::script::Machine::posts

use std::collections::HashMap;

use crate::App;
use crate::formats::esm::{Standing, commute::Passage};
use crate::game::people::LIVE_RADIUS;

/// Combien d'habitants se demandent où aller à chaque image. Les 756 y passent en trois secondes.
const PER_FRAME: usize = 4;
/// À quelle distance du seuil on passe la porte : une largeur de porte.
const THRESHOLD: f32 = 70.0;
/// Une porte plus lointaine ne se rejoint pas à pied : c'est la portée des trajets d'un paquet de voyage.
const WALK: f32 = 4096.0;
/// Au-delà, quelqu'un qui disparaît ne se remarque plus.
const UNNOTICED: f32 = 4000.0;
/// Qui suit un habitant dans les vingt secondes le trouve encore sur le pas de la porte.
const DOORSTEP: f32 = 20.0;
/// La hauteur où l'on regarde quelqu'un : la poitrine.
const CHEST: f32 = 80.0;

/// Quelqu'un en route pour une porte.
#[derive(Debug, Clone, Copy)]
struct Trip {
    leg: Passage,
    to: Standing,
    package: u32,
    /// Il s'est levé et marche.
    walking: bool,
    /// Le temps qu'on lui laisse, en secondes.
    left: f32,
}

pub(crate) struct Commutes {
    turn: usize,
    trips: HashMap<u32, Trip>,
    /// Ceux qui viennent de passer une porte, et quand.
    doorsteps: HashMap<u32, f32>,
    clock: f32,
    /// Le joueur vient d'arriver quelque part : tout le monde y est déjà à sa place.
    pub(crate) arriving: bool,
}

impl Default for Commutes {
    fn default() -> Self {
        Self { turn: 0, trips: HashMap::new(), doorsteps: HashMap::new(), clock: 0.0, arriving: true }
    }
}

fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Ce que le joueur voit de quelqu'un qui change de lieu.
#[derive(Debug, PartialEq)]
enum Course {
    /// Il s'en va, sous ses yeux.
    Leaves,
    /// Il arrive par la porte.
    Enters,
    /// Rien : il y est déjà.
    Unseen,
}

fn course(from: u32, to: u32, here: u32, settle: bool) -> Course {
    match () {
        _ if settle => Course::Unseen,
        _ if from == here => Course::Leaves,
        _ if to == here => Course::Enters,
        _ => Course::Unseen,
    }
}

impl App {
    /// Met chacun là où l'heure le veut, d'un coup : le joueur arrive, reprend une partie, ou a dormi.
    pub(crate) fn settle_commuters(&mut self) {
        self.commutes.arriving = false;
        let started = std::time::Instant::now();
        let trips: Vec<u32> = self.commutes.trips.keys().copied().collect();
        trips.into_iter().for_each(|who| self.drop_trip(who));
        for rank in 0..self.scene.contents.commuters.len() {
            self.commute(rank, true);
        }
        let away = self.scene.machine.posts().len();
        println!("[Trajet] {away} habitants hors de chez eux, placés en {:.1?}.", started.elapsed());
    }

    pub(crate) fn tick_commuters(&mut self, dt: f32) {
        self.commutes.clock += dt;
        if self.wake.is_some() {
            return;
        }
        let walkers: Vec<u32> = self.commutes.trips.keys().copied().collect();
        for who in walkers {
            self.advance_trip(who, dt);
        }
        let count = self.scene.contents.commuters.len();
        for _ in 0..PER_FRAME.min(count) {
            self.commutes.turn = (self.commutes.turn + 1) % count;
            self.commute(self.commutes.turn, false);
        }
    }

    /// Demande à l'habitant de ce rang où il devrait être, et l'y mène s'il n'y est pas. `settle` : sans
    /// trajet, il y est déjà.
    fn commute(&mut self, rank: usize, settle: bool) {
        /// `GetRandomPercent`.
        const RANDOM_PERCENT: u16 = 77;
        let contents = self.scene.contents.clone();
        let commuter = &contents.commuters[rank];
        let who = commuter.form;
        let at = self.scene.machine.posts().get(&who).copied().unwrap_or(commuter.home);
        let machine = &self.scene.machine;
        // Un mort reste où il est, et celui qu'un script a mis hors de ses habitudes y attend la suite.
        if machine.is_dead(who) || !machine.can_act(who) || !machine.is_present(who) || self.hidden.contains(&who)
            || machine.combat_target(who).is_some() || !commuter.frequents(at.place)
            // Un ordre passe devant son emploi du temps, et mène ses propres trajets.
            || machine.order_of(who).is_some() || machine.is_restrained(who)
        {
            return;
        }
        let conditions = |package: &u32| contents.package_conditions.get(package);
        // Tiré au sort, il changerait d'avis en chemin.
        if commuter.jobs.iter().filter_map(|(package, _)| conditions(package)).flatten().any(|c| c.function == RANDOM_PERCENT) {
            return;
        }
        let player = machine.player_form();
        let hour = self.scene.sky.hour();
        let job = commuter.jobs.iter().find(|(package, _)| {
            contents.packages[package].on_duty(hour)
                && conditions(package).is_none_or(|c| self.scene.machine.holds(c, who, player))
        });
        let Some(&(package, Some(to))) = job else { return self.drop_trip(who) };
        let here = self.scene.here;
        if to.place == at.place {
            self.drop_trip(who);
            // Il y est, mais resté sur le seuil depuis que le joueur l'a vu partir.
            let fresh = self.commutes.doorsteps.get(&who).is_some_and(|since| self.commutes.clock - since < DOORSTEP);
            let waits = || contents.passages.iter().any(|way| way.to.place == at.place && way.to.position == at.position);
            if settle && !fresh && waits() {
                self.transfer(who, package, to);
            }
            return;
        }
        match course(at.place, to.place, here, settle) {
            Course::Leaves => self.set_out(who, package, to),
            Course::Enters => self.come_in(who, package, at, to),
            Course::Unseen => self.transfer(who, package, to),
        }
    }

    /// Passe-t-il une porte en ce moment ?
    pub(crate) fn is_leaving(&self, who: u32) -> bool {
        self.commutes.trips.contains_key(&who)
    }

    /// Un ordre l'envoie dans un autre lieu.
    pub(crate) fn leave_for(&mut self, who: u32, package: u32, to: Standing) {
        self.scene.machine.set_package(who, package);
        self.set_out(who, package, to);
    }

    /// Un ordre atteint quelqu'un qui n'est pas ici : il entre par la porte, ou change de lieu sans témoin.
    pub(crate) fn arrive_from(&mut self, who: u32, package: u32, from: Standing, to: Standing) {
        match course(from.place, to.place, self.scene.here, false) {
            Course::Enters => self.come_in(who, package, from, to),
            _ => self.transfer(who, package, to),
        }
    }

    /// Le pose à destination, sans que personne l'ait vu en route.
    fn transfer(&mut self, who: u32, package: u32, to: Standing) {
        self.commutes.trips.remove(&who);
        self.commutes.doorsteps.remove(&who);
        self.change_place(who, to);
        let conditional = self.hesitates(who);
        if let Some(cast) = self.scene.cast_of(to.place) {
            // Sans condition, son horaire le mènera de lui-même, aujourd'hui comme demain.
            if conditional {
                cast.follow_package(who, package);
            }
            cast.install(who);
        }
        // Un ordre qui l'envoyait là est rempli.
        if self.scene.machine.order_of(who) == Some(package) {
            self.scene.machine.fulfil(who, package);
        }
    }

    /// Le fait entrer par la porte, là où le joueur se trouve.
    fn come_in(&mut self, who: u32, package: u32, from: Standing, to: Standing) {
        let contents = self.scene.contents.clone();
        match contents.route(from, to.place, Some(to.position)).and_then(|legs| legs.last().copied()) {
            Some(leg) if !self.nearby(leg.to.position) => self.transfer(who, package, to),
            Some(leg) => {
                println!("[Trajet] {who:08X} entre par la porte {:08X}.", leg.twin);
                self.sound_door(leg.twin);
                self.step_out(who, leg.to);
            }
            // Aucune porte n'y mène : il attend que le joueur regarde ailleurs.
            None if !self.noticed(to.position) => {
                self.step_out(who, to);
            }
            None => {}
        }
    }

    fn step_out(&mut self, who: u32, at: Standing) {
        self.commutes.doorsteps.insert(who, self.commutes.clock);
        self.change_place(who, at);
    }

    /// Il quitte un lieu pour l'autre. Son corps d'ici et celui de là-bas oublient ce qu'ils faisaient.
    pub(crate) fn change_place(&mut self, who: u32, to: Standing) {
        for place in [self.scene.here, to.place] {
            if let Some(cast) = self.scene.cast_of(place) {
                cast.resume(who);
            }
        }
        // Le meuble où un script l'avait assis est resté derrière lui.
        if self.scene.machine.furniture_of(who) != 0 {
            self.scene.machine.sit(who, 0);
        }
        self.scene.machine.post(who, to);
        self.move_to(who, to);
    }

    /// Le met en route vers la première porte de son trajet.
    fn set_out(&mut self, who: u32, package: u32, to: Standing) {
        if self.commutes.trips.get(&who).is_some_and(|trip| trip.to == to) {
            return;
        }
        let here = self.scene.here;
        let Some((_, position)) = self.residents().into_iter().find(|&(r, _)| r == who) else { return };
        if !self.nearby(position) {
            return self.transfer(who, package, to);
        }
        let from = Standing { place: here, position, yaw: 0.0 };
        let leg = self.scene.contents.route(from, to.place, Some(to.position)).and_then(|legs| legs.first().copied());
        let leg = leg.filter(|leg| {
            flat(position, leg.from.position) <= WALK && self.scene.cast().is_some_and(|cast| cast.leads(who, leg.from.position))
        });
        match leg {
            Some(leg) => {
                println!("[Trajet] {who:08X} sort par la porte {:08X}.", leg.door);
                self.scene.machine.sit(who, 0);
                if let Some(cast) = self.scene.cast_here() {
                    cast.take_leave(who);
                }
                self.commutes.trips.insert(who, Trip { leg, to, package, walking: false, left: 15.0 });
            }
            None if !self.noticed(position) => self.transfer(who, package, to),
            None => {}
        }
    }

    fn advance_trip(&mut self, who: u32, dt: f32) {
        let Some(mut trip) = self.commutes.trips.get(&who).copied() else { return };
        let position = self.residents().into_iter().find(|&(r, _)| r == who).map(|(_, at)| at);
        let machine = &self.scene.machine;
        let Some(position) = position.filter(|_| machine.can_act(who) && !machine.is_dead(who) && machine.combat_target(who).is_none())
        else {
            return self.drop_trip(who);
        };
        // On ne quitte pas quelqu'un au milieu d'une phrase.
        if self.dialogue.as_ref().and_then(|d| d.current.as_ref()).is_some_and(|c| c.speaker == who || c.target == who) {
            return;
        }
        let away = flat(position, trip.leg.from.position);
        trip.left -= dt;
        if !trip.walking && self.scene.cast().is_some_and(|cast| cast.is_up(who)) {
            // Une minute pour 3 000 unités : l'allure de marche est de 77 par seconde.
            (trip.walking, trip.left) = (true, 10.0 + away / 50.0);
            self.send(who, trip.package, trip.leg.from.position);
        }
        self.commutes.trips.insert(who, trip);
        if trip.walking && away <= THRESHOLD {
            self.sound_door(trip.leg.door);
            self.commutes.trips.remove(&who);
            println!("[Trajet] {who:08X} a passé la porte {:08X}.", trip.leg.door);
            match trip.leg.to.place == trip.to.place {
                true => self.step_out(who, trip.leg.to),
                false => self.transfer(who, trip.package, trip.to),
            }
        } else if trip.left <= 0.0 {
            // Un meuble ou quelqu'un barre le chemin.
            match self.noticed(position) {
                true => self.drop_trip(who),
                false => self.transfer(who, trip.package, trip.to),
            }
        }
    }

    /// Il renonce, et reprend ce qu'il faisait.
    fn drop_trip(&mut self, who: u32) {
        if self.commutes.trips.remove(&who).is_none() {
            return;
        }
        self.directed.remove(&who);
        self.scene.refresh_packages = true;
        if let Some(cast) = self.scene.cast_here() {
            cast.resume(who);
        }
    }

    /// Ses paquets dépendent-ils d'autre chose que de l'heure ?
    fn hesitates(&self, who: u32) -> bool {
        let contents = &self.scene.contents;
        contents
            .commuters
            .binary_search_by_key(&who, |c| c.form)
            .is_ok_and(|rank| contents.commuters[rank].jobs.iter().any(|(package, _)| contents.package_conditions.contains_key(package)))
    }

    /// À l'autre bout du désert, personne ne marche : voir [`LIVE_RADIUS`].
    fn nearby(&self, at: [f32; 3]) -> bool {
        self.renderer.as_ref().is_some_and(|r| flat(r.camera().position, at) < LIVE_RADIUS)
    }

    /// Le joueur verrait-il quelqu'un apparaître ou disparaître ici ?
    pub(crate) fn noticed(&self, at: [f32; 3]) -> bool {
        let Some(renderer) = self.renderer.as_ref() else { return false };
        let camera = renderer.camera();
        let to: [f32; 3] = std::array::from_fn(|i| at[i] + if i == 2 { CHEST } else { 0.0 } - camera.position[i]);
        let far = to.iter().map(|v| v * v).sum::<f32>().sqrt().max(1.0);
        let way = to.map(|v| v / far);
        let ahead: f32 = camera.forward().iter().zip(way).map(|(a, b)| a * b).sum();
        // Derrière un mur, on n'est pas vu ; à la marge du champ, si.
        far < UNNOTICED && ahead > 0.3 && self.scene.solid().ray(camera.position, way, far).is_none()
    }

    fn sound_door(&mut self, door: u32) {
        if let Some((sound, position)) = self.scene.reachables().get(door).map(|item| (item.open_sound, item.position)) {
            self.audio.play_at(sound, position);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_those_in_the_player_s_place_are_seen_walking() {
        let (lobby, street, house) = (1, 0, 2);
        assert_eq!(course(lobby, house, lobby, false), Course::Leaves);
        assert_eq!(course(lobby, house, house, false), Course::Enters);
        assert_eq!(course(lobby, house, street, false), Course::Unseen);
        // À l'arrivée du joueur, tout le monde a déjà fait le chemin.
        for here in [lobby, street, house] {
            assert_eq!(course(lobby, house, here, true), Course::Unseen);
        }
    }

    #[test]
    fn everyone_is_settled_on_the_first_frame() {
        assert!(Commutes::default().arriving);
    }
}
