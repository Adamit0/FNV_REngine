//! La file du V.A.T.S. jouée : le joueur se montre, vise, tire au ralenti, et la caméra du jeu
//! suit chaque attaque.
//!
//! Les plans viennent du plugin (`CAMS`, choisis par l'arbre des `CPTH`) et de leurs modèles
//! animés. Chacun porte son ralenti : `DocuCamGunRight01c` ne laisse à la cible qu'un centième de
//! sa vitesse, et un tiers au tireur. Le monde avance donc au pas de la cible ([`Pace::world`]) et
//! le corps du joueur au sien ([`Pace::body`]).
//!
//! Une balle touche d'après la chance affichée, et atteint le membre choisi : c'est la règle du
//! V.A.T.S., où la dispersion de l'arme n'est comptée que dans cette chance. Celles qui manquent
//! passent à côté et s'arrêtent où elles peuvent, décor ou voisin. Chaque attaque paie ses PA et
//! ses munitions au moment où elle part : une cible morte entre-temps ne coûte rien.
//!
//! Un coup se porte de près. Le joueur s'élance pendant que son bras s'arme, et arrive à portée quand
//! le geste touche ; il reste ensuite là où il a frappé. Le geste vient de l'arbre du plugin, qui
//! baisse le bras pour une jambe et sépare le poing du gantelet.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::App;
use crate::arms::Struck;
use crate::formats::esm::cameras::{Moment, Shot, Who};
use crate::formats::esm::dialogue::Condition;
use crate::formats::esm::{Weapon, vats::Part};
use crate::formats::nif::camera::Path;
use crate::game::script::{Machine, Swing};
use crate::game::vats::{self, Order, rounds};
use crate::hostiles::roll;
use crate::render::camera::vec3_dot;

/// Hauteur du milieu du corps, l'origine des caméras du jeu.
const CORE: f32 = 70.;
/// La caméra reste à cette distance du mur qui la gêne.
const WALL: f32 = 12.;
/// Rien ne part avant : il faut le temps de reconnaître la scène.
const AIMING: f32 = 0.35;
/// Et tout part avant, même au centième de la vitesse.
const LATEST: f32 = 2.2;
/// Entre deux balles d'une rafale, en temps réel : plus court, elles se confondraient.
const BURST_GAP: f32 = 0.16;
/// Un coup siffle un peu avant de toucher, dans le temps du corps. Les séquences placent leur repère
/// `Sound` de 0,07 à 0,17 s avant `Hit`.
const WHOOSH: f32 = 0.13;

type Point = [f32; 3];

/// Ce que le temps devient pendant un plan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Pace {
    pub world: f32,
    pub body: f32,
}

#[derive(Debug, Clone)]
struct Reel {
    shot: Shot,
    path: Arc<Path>,
}

struct Attack {
    order: Order,
    part: Part,
    cost: f32,
    reels: Vec<Reel>,
    current: usize,
    /// Depuis le début du plan, puis dans le film de sa caméra.
    shown: f32,
    film: f32,
    /// Depuis le début de l'attaque, en temps réel et dans celui du tireur.
    real: f32,
    body: f32,
    /// Quand le geste lâche son coup, dans le temps du tireur.
    release: f32,
    /// Où s'arrêter devant la cible, pour un coup ; et si son sifflement est parti.
    stand: Option<f32>,
    whooshed: bool,
    /// Une ligne par coup de détente : lesquels de ses projectiles touchent.
    volleys: VecDeque<Vec<bool>>,
    next: f32,
    /// Temps écoulé depuis le dernier coup.
    landed: Option<f32>,
}

#[derive(Default)]
pub(crate) struct Playback {
    orders: VecDeque<Order>,
    /// La file ne doit pas se poursuivre avec une arme changée pendant le ralenti.
    weapon: u32,
    attack: Option<Attack>,
    /// Temps réel avant l'attaque suivante.
    pause: f32,
    /// Vers où le joueur est tourné (radians, depuis +X vers +Y).
    pub yaw: f32,
    /// La dernière cible, que la vue retrouve en sortant.
    target: Option<Point>,
    /// La dernière image filmée : position, regard, haut.
    view: Option<[Point; 3]>,
    count: u32,
    /// Le geste du dernier coup, que le jeu ne répète pas.
    swing: u32,
}

impl Playback {
    pub(crate) fn new(orders: Vec<Order>, weapon: u32, yaw: f32, pause: f32) -> Self {
        Self { orders: orders.into(), weapon, yaw, pause, ..Default::default() }
    }

    pub(crate) fn pace(&self) -> Pace {
        match self.attack.as_ref().and_then(|a| Some((a, a.reels.get(a.current)?))) {
            Some((attack, Reel { shot, .. })) => {
                let body = shot.world * shot.player;
                // Un coup s'arme bien plus longtemps qu'une détente ne se presse : au centième de la
                // vitesse, il n'arriverait jamais. Il part à temps, quitte à ralentir moins.
                let least = if attack.stand.is_some() && attack.landed.is_none() { attack.release / LATEST } else { 0. };
                Pace { world: shot.world * shot.target, body: body.max(least) }
            }
            None => Pace { world: 0.3, body: 1. },
        }
    }

    /// Un plan a déjà été montré. Avant, la vue part encore des yeux du joueur.
    pub(crate) fn filmed(&self) -> bool {
        self.view.is_some()
    }

    /// Celui dont la barre de vie s'affiche.
    pub(crate) fn victim(&self) -> Option<&Order> {
        self.attack.as_ref().map(|a| &a.order).or_else(|| self.orders.front())
    }
}

impl Attack {
    /// Passe au plan `next`.
    fn cut(&mut self, next: usize) {
        let same = self.reels[self.current].shot.model.eq_ignore_ascii_case(&self.reels[next].shot.model);
        if !same || self.reels[next].shot.restart {
            self.film = 0.;
        }
        self.current = next;
        self.shown = 0.;
    }

    /// Le plan suivant de ce moment, après celui qu'on montre.
    fn later(&self, moment: Moment) -> Option<usize> {
        (self.current + 1..self.reels.len()).find(|&i| self.reels[i].shot.moment == moment)
    }

    /// Avance d'une image. Rend `true` si l'on vient de changer de plan.
    fn step(&mut self, real: f32, body: f32) -> bool {
        self.real += real;
        self.body += body;
        self.shown += real;
        self.film += real;
        if let Some(since) = &mut self.landed {
            *since += real;
        }
        let shot = &self.reels[self.current].shot;
        let moment = if self.landed.is_some() { Moment::Hit } else { shot.moment };
        match self.later(moment).filter(|_| shot.longest > 0. && self.shown >= shot.longest) {
            Some(next) => {
                self.cut(next);
                true
            }
            None => false,
        }
    }

    fn fires(&self) -> bool {
        !self.volleys.is_empty()
            && match self.landed {
                None => self.real >= LATEST && self.stand.is_none() || self.real >= AIMING && self.body >= self.release,
                Some(since) => since >= self.next,
            }
    }

    /// Rien ne part avant d'avoir retrouvé le membre et vérifié les deux réserves.
    /// Une rafale coûte une seule fois ses PA, mais chaque départ consomme sa munition.
    fn pay(&self, machine: &mut Machine, form: u32, weapon: &Weapon) -> bool {
        if vats::in_hand(machine) != form || !machine.player().weapon_out || !machine.can_target(self.order.form) {
            return false;
        }
        if weapon.anim_type == 13 {
            return self.landed.is_none() && machine.throw_weapon(form, self.cost);
        }
        let rounds = if weapon.ammo == 0 { 0 } else { weapon.ammo_use.max(1) };
        if machine.player().clip < rounds || (self.landed.is_none() && !machine.spend_ap(self.cost)) {
            return false;
        }
        let paid = machine.spend(rounds);
        if paid {
            machine.wear_weapon();
        }
        paid
    }

    /// Le plan a assez duré. `last` : plus rien ne suit, ou la cible tombe, et on s'attarde.
    fn over(&self, last: bool) -> bool {
        let shot = &self.reels[self.current].shot;
        let hold = shot.shortest.clamp(0.7, 2.2) + if last { 0.8 } else { 0. };
        self.volleys.is_empty() && self.landed.is_some_and(|since| since >= hold)
    }
}

impl App {
    /// Une image des attaques en cours, après que le corps du joueur a pris sa pose.
    pub(crate) fn tick_playback(&mut self, real: f32, body: f32) {
        let Some(mut play) = self.playback.take() else { return };
        if self.renderer.is_none() {
            return;
        }
        let Some(mut attack) = play.attack.take() else {
            play.pause -= real;
            if play.pause > 0. {
                self.playback = Some(play);
                return self.hold_view();
            }
            if vats::in_hand(&self.scene.machine) != play.weapon || !self.scene.machine.player().weapon_out {
                return self.end_playback(play);
            }
            while let Some(order) = play.orders.pop_front() {
                if let Some(attack) = self.begin_attack(order, &mut play) {
                    self.enter_shot(None, &attack.reels[0].shot);
                    self.film_reel(&attack, &mut play);
                    play.attack = Some(attack);
                    self.playback = Some(play);
                    return;
                }
            }
            return self.end_playback(play);
        };

        let before = attack.reels[attack.current].shot.effect;
        let mut cut = attack.step(real, body);
        if attack.fires() {
            let first = attack.landed.is_none();
            if self.fire_volley(&mut attack, play.count, play.weapon) {
                play.count += 1;
                attack.landed = Some(0.);
                attack.next = BURST_GAP;
                if first && let Some(next) = attack.later(Moment::Hit) && attack.reels[attack.current].shot.moment != Moment::Hit {
                    attack.cut(next);
                    cut = true;
                }
            } else if first {
                // Pas de plan d'impact pour un coup annulé. Seul l'effet du plan précédent est actif.
                self.scene.machine.drop_effect(before);
                self.playback = Some(play);
                return;
            } else {
                attack.volleys.clear();
            }
        }
        if cut {
            self.enter_shot(Some(before), &attack.reels[attack.current].shot);
        }
        let dead = self.scene.machine.is_dead(attack.order.form);
        let last = dead || play.orders.is_empty();
        if let Some((_, heart)) = self.limb_place(attack.order.form, &attack.part.bone) {
            play.target = Some(heart);
        }
        if attack.over(last) {
            self.scene.machine.drop_effect(attack.reels[attack.current].shot.effect);
            play.pause = self.scene.contents.setting("fVATSPlaybackDelay", 0.17);
            self.playback = Some(play);
            return;
        }
        self.film_reel(&attack, &mut play);
        self.lunge(&mut attack, body);
        play.attack = Some(attack);
        self.playback = Some(play);
    }

    /// Rapproche le joueur pendant que le coup s'arme. Le corps se dessine à l'image suivante, après
    /// que le décor l'a retenu.
    fn lunge(&mut self, attack: &mut Attack, body: f32) {
        let Some(stand) = attack.stand.filter(|_| attack.landed.is_none()) else { return };
        if !attack.whooshed && attack.body + WHOOSH >= attack.release {
            attack.whooshed = true;
            let chest = lift(self.player.feet, self.scene.movement.eye_height * 0.75);
            let weapon = self.scene.contents.weapons.get(&vats::in_hand(&self.scene.machine));
            let sound = weapon.map_or(0, |w| if w.sound_3d != 0 { w.sound_3d } else { w.sound_2d });
            self.audio.play_at(sound, chest);
        }
        let Some((_, there)) = self.residents().into_iter().find(|&(id, _)| id == attack.order.form) else { return };
        // Le pas porte jusqu'au dernier dixième du geste.
        let left = (attack.release * 0.9 - (attack.body - body)).max(0.);
        self.player.feet = approach(self.player.feet, there, stand, body, left);
    }

    /// L'effet d'image du plan remplace celui du précédent.
    fn enter_shot(&mut self, before: Option<u32>, shot: &Shot) {
        if let Some(before) = before {
            self.scene.machine.drop_effect(before);
        }
        self.scene.machine.show_effect(shot.effect, 1.);
    }

    /// Fin de la file, ou mort du joueur : la vue revient à ses yeux, tournée vers la cible.
    pub(crate) fn end_playback(&mut self, play: Playback) {
        if let Some(attack) = &play.attack {
            self.scene.machine.drop_effect(attack.reels[attack.current].shot.effect);
        }
        self.leave_focus();
        let eye = self.eyes();
        if let (Some(renderer), Some(target)) = (self.renderer.as_mut(), play.target) {
            let look = unit(sub(target, eye));
            renderer.set_camera_pose(eye, look[1].atan2(look[0]).to_degrees(), look[2].clamp(-1., 1.).asin().to_degrees());
        }
        self.avatar.face_now();
        self.audio.play_interface("uivatsexit");
        self.console.print("V.A.T.S. — attaques terminées.");
    }

    fn eyes(&self) -> Point {
        lift(self.player.feet, self.scene.movement.eye_height)
    }

    /// La caméra peut rester sur le corps si la pose se perd. L'attaque, elle, exige son os.
    fn limb_place(&mut self, form: u32, bone: &str) -> Option<(Option<Point>, Point)> {
        let feet = self.residents().into_iter().find(|&(id, _)| id == form)?.1;
        let eye = self.renderer.as_ref()?.camera().position;
        let data = self.scene.contents.clone();
        let body = data.resolved_actor(self.scene.machine.base_of(form))?.body_data;
        let torso = data.body_parts.get(&body).and_then(|parts| parts.iter().find(|p| p.kind == 0));
        let mut found = None;
        self.scene.cast_here()?.visit_bones(eye, |who, position| {
            if who == form {
                let heart = torso.and_then(|part| position(&part.bone));
                found = Some((position(bone), heart));
            }
        });
        let (limb, heart) = found.unwrap_or_default();
        let heart = heart.unwrap_or_else(|| lift(feet, CORE));
        Some((limb, heart))
    }

    /// Prépare une attaque : les coups sont tirés au sort, puis le plugin choisit ses plans.
    fn begin_attack(&mut self, order: Order, play: &mut Playback) -> Option<Attack> {
        if self.hidden.contains(&order.form) || !self.scene.machine.can_target(order.form) {
            println!("[V.A.T.S.] {} n'est plus une cible : attaque annulée.", order.name);
            return None;
        }
        let data = self.scene.contents.clone();
        let form = vats::in_hand(&self.scene.machine);
        let weapon = data.weapons.get(&form)?;
        let reach = vats::reach(&data, weapon);
        // La cible a pu s'éloigner depuis le choix. L'élan rattrape un peu, pas une fuite.
        if reach.is_some_and(|r| self.apart(order.form) > r.strike * 1.25) {
            println!("[V.A.T.S.] {} est hors de portée : attaque annulée.", order.name);
            return None;
        }
        let body = data.resolved_actor(self.scene.machine.base_of(order.form))?.body_data;
        let part = data.body_parts.get(&body)?.iter().find(|p| p.kind == order.kind)?.clone();
        let points = self.scene.machine.action_points();
        let cost = crate::game::vats::price(&data, &mut self.scene.machine, points)?;
        let (limb, heart) = self.limb_place(order.form, &part.bone)?;
        let limb = limb?;

        let seed = self.scene.machine.clock().to_bits() ^ order.form.rotate_left(7) ^ play.count.wrapping_mul(0x9E37);
        let projectiles = if weapon.anim_type == 13 { 1 } else { weapon.projectiles };
        let volleys: VecDeque<Vec<bool>> = (0..rounds(weapon))
            .map(|round| {
                let odds = f32::from(order.chance) / 100.;
                (0..projectiles).map(|shot| roll(seed, round * 64 + shot) < odds).collect()
            })
            .collect();
        let hits = volleys.iter().flatten().filter(|&&hit| hit).count();

        let feet = self.player.feet;
        play.yaw = (heart[1] - feet[1]).atan2(heart[0] - feet[0]);
        play.target = Some(heart);
        self.avatar.face_now();
        // Un coup se filme d'où il sera porté.
        let there = self.residents().into_iter().find(|&(id, _)| id == order.form)?.1;
        let spot = reach.map_or(feet, |r| approach(feet, there, r.stand, 1., 0.));
        let damage = hits as f32 * (weapon.damage + self.scene.machine.brawn(form));
        let fatal = damage >= self.scene.machine.health_fraction(order.form) * 100.;
        let reels = self.choose_reels(&order, weapon, form, hits, fatal, lift(spot, CORE), heart, seed);
        let vfs = self.vfs.clone()?;
        let mut swing = None;
        if reach.is_some() {
            let blow = Swing { weapon: form, target: order.form, height: limb[2] - there[2], fatal, last: play.swing };
            let mut draws = 0;
            let mut draw = || {
                draws += 1;
                roll(seed ^ 0xB10, draws)
            };
            if let Some(idle) = self.scene.machine.vats_swing(&data.gestures, &blow, &mut draw) {
                play.swing = idle;
                let path = &data.gestures.idles[&idle].path;
                println!("[V.A.T.S.] Geste : {path}.");
                swing = self.avatar.swing(&vfs, path);
            }
        }
        let release = swing.or_else(|| self.avatar.attack(&vfs, &data)).map_or(0., |(hit, _)| hit);
        println!(
            "[V.A.T.S.] {} : {}, {} % — {hits} {} au but ; caméra {}.",
            order.name, order.limb, order.chance, if reach.is_some() { "coup" } else { "projectile(s)" }, reels[0].shot.model,
        );
        let (shown, film, real, body, next) = (0., 0., 0., 0., 0.);
        Some(Attack { order, part, cost, reels, current: 0, shown, film, real, body, release, stand: reach.map(|r| r.stand), whooshed: false, volleys, next, landed: None })
    }

    /// Interroge l'arbre des caméras. Un plan bouché par un mur laisse la place au suivant ; s'il
    /// n'en reste aucun, une vue par-dessus l'épaule.
    fn choose_reels(
        &self, order: &Order, weapon: &Weapon, form: u32, hits: usize, fatal: bool, from: Point, to: Point, seed: u32,
    ) -> Vec<Reel> {
        let machine = &self.scene.machine;
        let data = &self.scene.contents;
        let solid = self.scene.solid();
        let [right, ahead, _] = axes(from, to);
        // La place libre d'un côté, jusqu'à dix mètres.
        let room = |at: Point, way: Point| solid.ray(at, way, 700.).unwrap_or(700.);
        let sides = [right, right.map(|v| -v), ahead.map(|v| -v), ahead];
        let mut draws = 0;
        let mut value = |condition: &Condition| {
            let [what, which] = condition.params;
            let flag = |yes: bool| Some(f32::from(yes));
            match condition.function {
                1 => Some(length(sub(to, from))),
                77 => {
                    draws += 1;
                    Some((roll(seed ^ 0xCA3, draws) * 100.).floor())
                }
                300 => flag(self.scene.here != 0),
                408 => match what {
                    0 => flag(which == form),
                    2 => flag(which == machine.base_of(order.form)),
                    4 => Some(length(sub(to, from))),
                    7 => flag(hits > 0),
                    11 => flag(fatal),
                    15 => flag(which == u32::from(weapon.anim_type)),
                    // Ni coup critique, ni démembrement, ni Mystérieux inconnu : tout cela est faux.
                    6 | 8 | 12 | 13 | 14 | 16 => Some(0.),
                    _ => None,
                },
                side @ 518..=521 => Some(room(to, sides[usize::from(side - 518)])),
                side @ 525..=528 => {
                    let way = sides[usize::from(side - 525)];
                    let free = room(from, way);
                    let spot = along(from, way, free.min(60.));
                    Some(if clear(solid, spot, to) { free } else { 0. })
                }
                _ => None,
            }
        };
        let read = |shot: &Shot| self.camera_path(&shot.model);
        let mut usable = |shots: &[&Shot]| {
            shots.iter().all(|shot| {
                read(shot).is_some_and(|path| {
                    [0., 1.].iter().all(|&time| {
                        let (eye, look, ..) = frame(shot, &path, time, from, to, to);
                        clear(solid, if shot.place == Who::Target { to } else { from }, eye) && clear(solid, eye, look)
                    })
                })
            })
        };
        let shots = data.cameras.choose(&mut value, &mut usable).unwrap_or_else(|| vec![over_shoulder()]);
        shots
            .into_iter()
            .map(|shot| Reel { path: self.camera_path(&shot.model).unwrap_or_default(), shot })
            .collect()
    }

    fn camera_path(&self, model: &str) -> Option<Arc<Path>> {
        if let Some(path) = self.films.borrow().get(model) {
            return path.clone();
        }
        let read = self.vfs.as_ref().and_then(|vfs| vfs.read_mesh(model).ok());
        let path = read.and_then(|bytes| Path::read(&bytes).ok()).map(Arc::new);
        if path.is_none() && !model.is_empty() {
            eprintln!("[V.A.T.S.] Caméra illisible : {model}");
        }
        self.films.borrow_mut().insert(model.to_owned(), path.clone());
        path
    }

    /// Un coup de détente. Même un tir manqué est payé s'il est parti.
    fn fire_volley(&mut self, attack: &mut Attack, count: u32, form: u32) -> bool {
        let Some(volley) = attack.volleys.pop_front() else { return false };
        let data = self.scene.contents.clone();
        let Some(weapon) = data.weapons.get(&form) else { return false };
        let blow = attack.stand.is_some();
        let thrown = weapon.anim_type == 13;
        let chest = if thrown { self.chest() } else { lift(self.player.feet, self.scene.movement.eye_height * 0.75) };
        let Some((limb, heart)) = self.limb_place(attack.order.form, &attack.part.bone) else { return false };
        let muzzle = self.avatar.muzzle().filter(|_| !blow && !thrown);
        let from = muzzle.unwrap_or(chest);
        let flight = vats::flight::Flight::for_weapon(&data, &mut self.scene.machine, form, self.scene.movement.gravity);
        let Some(limb) = self.vats_line(attack.order.form, from, limb, flight) else { return false };
        if !attack.pay(&mut self.scene.machine, form, weapon) {
            let machine = &self.scene.machine;
            if vats::in_hand(machine) == form && machine.player().weapon_out && machine.can_target(attack.order.form)
                && !thrown && weapon.ammo != 0 && machine.player().clip < weapon.ammo_use.max(1)
            {
                self.audio.play_at(weapon.sound_empty, chest);
            }
            return false;
        }
        if !blow {
            let sound = if weapon.sound_2d != 0 { weapon.sound_2d } else { weapon.sound_3d };
            self.audio.play_at(sound, from);
            if !thrown {
                self.resident_muzzle(muzzle, chest, limb);
            }
        }

        let player = self.scene.machine.player_form();
        let way = unit(sub(limb, from));
        let [right, _, up] = axes(from, limb);
        for (shot, hit) in volley.into_iter().enumerate() {
            let shot = shot as u32;
            if hit {
                let damage = self.scene.machine.vats_hit(attack.order.form, form);
                self.shove(attack.order.form, limb, way, form, damage);
                if damage > 0. {
                    self.scene.machine.wound(attack.order.form, &attack.part, damage, form, player);
                    self.maim(attack.order.form, &attack.part, form);
                } else if self.scene.machine.is_dead(attack.order.form) {
                    // La décharge continue sur celui que ses premiers plombs ont tué.
                    self.desecrate(attack.order.form, from, way, Some(&attack.part), form, 1.0);
                }
                let struck = Struck::Reference(attack.order.form, length(sub(limb, from)));
                self.show_impact(if shot < 2 { form } else { 0 }, from, way, &struck);
                continue;
            }
            // Un coup manqué ne va nulle part.
            if blow {
                continue;
            }
            // À côté : assez loin du corps pour que l'œil ne s'y trompe pas.
            let turn = roll(count ^ 0x51DE, shot) * std::f32::consts::PI;
            let off = 45. + 40. * roll(count ^ 0xFA11, shot);
            let aim: Point = std::array::from_fn(|k| heart[k] + (right[k] * turn.cos() + up[k] * turn.sin()) * off);
            let astray = unit(sub(aim, from));
            let struck = self.trace_past(from, astray, attack.order.form);
            if let Struck::Reference(other, _) = struck {
                self.scene.machine.hit(other, player, form);
            }
            self.show_impact(if shot < 2 { form } else { 0 }, from, astray, &struck);
            self.knock_at(&struck, from, astray, form);
        }
        self.apply_script_effects();
        true
    }

    /// Place la caméra du plan en cours.
    fn film_reel(&mut self, attack: &Attack, play: &mut Playback) {
        let (reel, film) = (attack.reels[attack.current].clone(), attack.film);
        let (form, bone) = (attack.order.form, attack.part.bone.clone());
        let Some((limb, heart)) = self.limb_place(form, &bone) else { return };
        let limb = limb.unwrap_or(heart);
        let from = lift(self.player.feet, CORE);
        let (eye, look, right_up, half) = frame(&reel.shot, &reel.path, film, from, heart, limb);
        let anchor = if reel.shot.place == Who::Target { heart } else { from };
        let eye = self.before_wall(anchor, eye);
        let base = unit(sub(look, eye));
        let [right, ahead, up] = basis(base);
        let mix = |v: Point| std::array::from_fn(|k| right[k] * v[0] + ahead[k] * v[1] + up[k] * v[2]);
        let turn = right_up;
        let forward = unit(mix([turn[0][1], turn[1][1], turn[2][1]]));
        let top = unit(mix([turn[0][2], turn[1][2], turn[2][2]]));
        let Some(renderer) = self.renderer.as_mut() else { return };
        renderer.set_field_of_view((half.atan() * 2.).to_degrees());
        renderer.set_camera_view(eye, forward, top);
        play.view = Some([eye, forward, top]);
    }

    /// Entre deux attaques la dernière image reste ; avant la première, celle du choix des cibles.
    fn hold_view(&mut self) {
        let filmed = self.playback.as_ref().and_then(|play| play.view);
        let focus = self.focus_view().map(|(position, forward)| [position, forward, [0., 0., 1.]]);
        let (Some([position, forward, up]), Some(renderer)) = (filmed.or(focus), self.renderer.as_mut()) else { return };
        renderer.set_camera_view(position, forward, up);
    }

    fn before_wall(&self, anchor: Point, eye: Point) -> Point {
        let far = length(sub(eye, anchor));
        let way = unit(sub(eye, anchor));
        match self.scene.solid().ray_surface(anchor, way, far + WALL, self.scene.relief()) {
            Some((hit, ..)) => along(anchor, way, (hit - WALL).clamp(0., far)),
            None => eye,
        }
    }
}

/// Avance vers `there` jusqu'à `stand` unités, au rythme qui y mène en `left` secondes. Ne recule
/// jamais. La hauteur suit : on frappe au niveau de la cible.
fn approach(feet: Point, there: Point, stand: f32, dt: f32, left: f32) -> Point {
    let way = sub(there, feet);
    let far = way[0].hypot(way[1]);
    if far <= stand || dt <= 0. {
        return feet;
    }
    let part = (dt / left.max(dt)).min(1.) * (far - stand) / far;
    along(feet, way, part)
}

/// Le plan de secours, quand tous les autres sont bouchés.
fn over_shoulder() -> Shot {
    Shot {
        model: r"meshes\VATSCameras\DefaultShootRight02.nif".into(),
        place: Who::Attacker,
        aim: Who::Target,
        world: 0.4,
        player: 1.,
        target: 0.5,
        longest: 5.,
        shortest: 0.8,
        ..Default::default()
    }
}

/// La caméra d'un plan : sa position, ce qu'elle regarde, la rotation en plus, et la tangente de son
/// demi-champ vertical.
fn frame(shot: &Shot, path: &Path, time: f32, from: Point, to: Point, limb: Point) -> (Point, Point, [[f32; 3]; 3], f32) {
    let view = path.at(time);
    let [right, ahead, up] = axes(from, to);
    let origin = if shot.place == Who::Target { to } else { from };
    let [x, y, z] = view.position;
    let eye = std::array::from_fn(|k| origin[k] + right[k] * x + ahead[k] * y + up[k] * z);
    let target = if shot.limb { limb } else { to };
    let (seen, other) = if shot.aim == Who::Target { (target, from) } else { (from, target) };
    let look = std::array::from_fn(|k| seen[k] + (other[k] - seen[k]) * shot.between);
    (eye, look, view.turn, view.half_height)
}

/// Droite, avant et haut d'une action qui va de `from` à `to`, à plat.
fn axes(from: Point, to: Point) -> [Point; 3] {
    let [x, y, _] = sub(to, from);
    let flat = x.hypot(y);
    let ahead = if flat > 1e-3 { [x / flat, y / flat, 0.] } else { [0., 1., 0.] };
    [[ahead[1], -ahead[0], 0.], ahead, [0., 0., 1.]]
}

/// Droite, avant et haut d'un regard.
fn basis(forward: Point) -> [Point; 3] {
    let flat = forward[0].hypot(forward[1]);
    let right = if flat > 1e-3 { [forward[1] / flat, -forward[0] / flat, 0.] } else { [1., 0., 0.] };
    let up = [
        right[1] * forward[2] - right[2] * forward[1],
        right[2] * forward[0] - right[0] * forward[2],
        right[0] * forward[1] - right[1] * forward[0],
    ];
    [right, forward, up]
}

fn clear(solid: &crate::game::collision::CollisionWorld, from: Point, to: Point) -> bool {
    let far = length(sub(to, from));
    far < 1. || solid.ray(from, unit(sub(to, from)), far).is_none()
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|k| a[k] - b[k])
}

fn along(from: Point, way: Point, far: f32) -> Point {
    std::array::from_fn(|k| from[k] + way[k] * far)
}

fn lift([x, y, z]: Point, by: f32) -> Point {
    [x, y, z + by]
}

fn length(v: Point) -> f32 {
    vec3_dot(v, v).sqrt()
}

fn unit(v: Point) -> Point {
    let far = length(v).max(1e-6);
    v.map(|x| x / far)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reel(moment: Moment, longest: f32, shortest: f32) -> Reel {
        let shot = Shot { moment, longest, shortest, world: 0.1, player: 3., target: 0.5, ..Default::default() };
        Reel { shot, path: Arc::default() }
    }

    fn attack(reels: Vec<Reel>, volleys: usize) -> Attack {
        let part = Part { name: String::new(), bone: String::new(), root: String::new(), kind: 0, value: 26, health: 20, chance: 50, absolute: false, ..Default::default() };
        let order = Order { form: 1, name: String::new(), limb: String::new(), kind: 0, chance: 50 };
        Attack {
            order, part, cost: 17., reels, current: 0, shown: 0., film: 0., real: 0., body: 0., release: 0.2, stand: None, whooshed: false,
            volleys: vec![vec![true]; volleys].into(), next: BURST_GAP, landed: None,
        }
    }

    #[test]
    fn no_points_or_rounds_leave_before_a_valid_shot() {
        let mut data = crate::formats::esm::EsmContents::default();
        let gun = Weapon { anim_type: 3, ammo: 2, ammo_use: 1, clip: 2, ..Default::default() };
        data.weapons.insert(3, gun.clone());
        let mut m = Machine::load(&data);
        let mut a = attack(Vec::new(), 2);
        m.sync_action_points(80., 80.);
        m.equip_weapon(3);
        assert!(!a.pay(&mut m, 3, &gun), "chargeur vide");
        assert_eq!(m.action_points(), 80.);
        m.give(2, 2);
        assert_eq!(m.reload(), 2);
        m.register_object(a.order.form, true);
        m.show(a.order.form, false);
        assert!(!a.pay(&mut m, 3, &gun), "cible disparue");
        m.show(a.order.form, true);
        assert!(!a.pay(&mut m, 4, &gun), "autre arme");
        m.set_weapon_out(false);
        assert!(!a.pay(&mut m, 3, &gun), "arme rangée");
        m.set_weapon_out(true);
        a.cost = 81.;
        assert!(!a.pay(&mut m, 3, &gun), "PA insuffisants");
        assert_eq!((m.action_points(), m.player().clip), (80., 2));

        a.cost = 17.;
        assert!(a.pay(&mut m, 3, &gun));
        assert_eq!((m.action_points(), m.player().clip), (63., 1));
        a.landed = Some(0.);
        assert!(a.pay(&mut m, 3, &gun));
        assert_eq!((m.action_points(), m.player().clip), (63., 0));
        assert!(!a.pay(&mut m, 3, &gun));
    }

    #[test]
    fn a_missed_throw_costs_one_knife_but_a_cancelled_one_costs_nothing() {
        let mut data = crate::formats::esm::EsmContents::default();
        let knife = Weapon { anim_type: 13, ..Default::default() };
        data.weapons.insert(3, knife.clone());
        let mut m = Machine::load(&data);
        let mut a = attack(Vec::new(), 1);
        a.volleys[0][0] = false;
        a.cost = 20.;
        m.sync_action_points(30., 30.);
        m.equip_weapon(3);
        assert!(!a.pay(&mut m, 3, &knife));
        m.give(3, 2);
        m.register_object(a.order.form, true);
        m.show(a.order.form, false);
        assert!(!a.pay(&mut m, 3, &knife));
        assert_eq!((m.throws_left(3), m.action_points()), (2, 30.));

        m.show(a.order.form, true);
        assert!(a.pay(&mut m, 3, &knife));
        assert_eq!((m.throws_left(3), m.action_points(), m.player().weapon), (1, 10., 3));
        assert!(!a.pay(&mut m, 3, &knife), "PA insuffisants");
        assert_eq!((m.throws_left(3), m.action_points()), (1, 10.));
        assert!(m.throw_weapon(3, 0.), "dernier couteau hors V.A.T.S.");
        assert_eq!((m.throws_left(3), m.action_points(), m.player().weapon), (0, 10., 0));
        assert!(!m.player().weapon_out);
        assert!(!m.throw_weapon(3, 0.));
    }

    #[test]
    fn each_shot_slows_the_world_and_the_shooter_apart() {
        let mut play = Playback { attack: Some(attack(vec![reel(Moment::Shoot, 5., 1.)], 1)), ..Default::default() };
        let pace = play.pace();
        assert!((pace.world - 0.05).abs() < 1e-6 && (pace.body - 0.3).abs() < 1e-6);
        play.attack = None;
        assert_eq!(play.pace().body, 1.);
    }

    #[test]
    fn the_shot_leaves_with_the_gesture_but_never_waits_forever() {
        let mut a = attack(vec![reel(Moment::Shoot, 5., 1.)], 1);
        a.step(0.1, 0.5);
        assert!(!a.fires(), "le geste est prêt, l'œil ne l'est pas");
        a.step(0.3, 0.);
        assert!(a.fires());
        let mut slow = attack(vec![reel(Moment::Shoot, 5., 1.)], 1);
        slow.step(1., 0.01);
        assert!(!slow.fires());
        slow.step(LATEST, 0.01);
        assert!(slow.fires());
    }

    #[test]
    fn a_blow_waits_for_its_gesture_and_the_camera_lets_it_arrive() {
        let slow = Reel { shot: Shot { world: 0.05, player: 1., longest: 5., ..Default::default() }, path: Arc::default() };
        let mut a = attack(vec![slow], 1);
        (a.stand, a.release) = (Some(69.), 1.1);
        a.step(LATEST + 1., 0.5);
        assert!(!a.fires(), "le poing n'est pas arrivé");
        let mut play = Playback { attack: Some(a), ..Default::default() };
        assert!((play.pace().body - 1.1 / LATEST).abs() < 1e-6);
        let a = play.attack.as_mut().unwrap();
        a.step(0.1, 0.7);
        assert!(a.fires());
        a.landed = Some(0.);
        assert!((play.pace().body - 0.05).abs() < 1e-6, "le coup porté, le ralenti reprend");
    }

    #[test]
    fn the_lunge_ends_at_arms_length_when_the_gesture_does() {
        let there = [300., 0., 20.];
        let mut feet = [0.; 3];
        for step in 0..10 {
            feet = approach(feet, there, 80., 0.1, 1. - step as f32 * 0.1);
        }
        assert!((feet[0] - 220.).abs() < 0.01 && feet[2] > 10., "{feet:?}");
        assert_eq!(approach(feet, there, 80., 0.1, 0.), feet, "arrivé");
        assert_eq!(approach([290., 0., 0.], there, 80., 0.1, 1.), [290., 0., 0.], "trop près : on ne recule pas");
    }

    #[test]
    fn a_burst_spaces_its_rounds_and_the_view_lingers_on_the_last() {
        let mut a = attack(vec![reel(Moment::Shoot, 0.5, 1.), reel(Moment::Hit, 4., 1.5)], 2);
        assert!(!a.step(0.6, 0.6), "rien n'a encore touché : pas de plan d'impact");
        a.volleys.pop_front();
        a.landed = Some(0.);
        assert_eq!(a.later(Moment::Hit), Some(1));
        a.cut(1);
        assert!(!a.fires());
        a.step(0.2, 0.);
        assert!(a.fires() && !a.over(false));
        a.volleys.pop_front();
        a.landed = Some(0.);
        a.step(1.6, 0.);
        assert!(a.over(false) && !a.over(true));
        a.step(1., 0.);
        assert!(a.over(true));
    }

    #[test]
    fn the_camera_stands_where_the_file_says() {
        // Tireur à l'origine, cible à l'est : la droite est au sud.
        let (from, to) = ([0., 0., 70.], [500., 0., 70.]);
        let [right, ahead, up] = axes(from, to);
        assert_eq!((right, ahead, up), ([0., -1., 0.], [1., 0., 0.], [0., 0., 1.]));
        let shot = Shot { place: Who::Attacker, aim: Who::Target, between: 0.5, ..Default::default() };
        let (_, look, ..) = frame(&shot, &Path::default(), 0., from, to, to);
        assert_eq!(look, [250., 0., 70.]);
        let [r, f, u] = basis([1., 0., 0.]);
        assert_eq!((r, f, u), ([0., -1., 0.], [1., 0., 0.], [0., 0., 1.]));
    }
}
