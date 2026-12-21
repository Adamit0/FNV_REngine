//! Les habitants qui se battent : repérer le joueur, le poursuivre, le frapper.
//!
//! La machine de script sait qui se bat contre qui ([`Machine::fighters`]) : un habitant touché
//! riposte, un script lance `StartCombat`, une créature agressive voit le joueur. Ce module fait
//! le reste, image après image, avec ce que seul le moteur connaît : où sont les gens, ce qu'ils
//! voient et à quelle distance ils frappent.
//!
//! **Un coup se tire comme un tir du joueur, en plus simple.** Un habitant à portée, qui voit sa
//! cible et lui fait face, frappe à la cadence de son arme. Le coup porte ou non selon la
//! distance ; ses dégâts sont ceux de l'arme, ou ceux de la créature (`DATA`+8 d'un `CREA` :
//! 5 pour le gecko du tutoriel de Sunny Smiles). Le joueur les encaisse dans sa fiche ; un
//! habitant, par la machine, qui fait partir ses blocs `OnHit` comme pour une balle du joueur.
//!
//! [`Machine::fighters`]: crate::game::script::exec::Machine::fighters

use crate::App;
use crate::formats::esm::EsmContents;
use crate::game::animator::Stance;
use crate::game::player::Mode;
use std::collections::{HashMap, HashSet};

/// Jusqu'où une créature agressive repère le joueur, si rien ne s'interpose.
const SIGHT: f32 = 2_000.0;
/// Le repérage ne se refait que deux fois par seconde : il lance un rayon par habitant.
const LOOK_EVERY: f32 = 0.5;
/// Au-delà, l'habitant renonce : sa cible lui a échappé.
const GIVE_UP: f32 = 6_000.0;
/// L'allonge d'une morsure ou d'un coup de poing, depuis les pieds de l'attaquant.
const REACH: f32 = 140.0;
/// Celle d'une arme blanche.
const MELEE_REACH: f32 = 170.0;
/// Portée d'une arme à feu dont le record ne dit rien.
const DEFAULT_RANGE: f32 = 3_000.0;
/// Les habitants tirent moins vite que leur arme ne le permet : ils visent.
const AIMING: f32 = 0.8;
/// Entre deux morsures ou deux coups de poing.
const MELEE_INTERVAL: f32 = 1.5;
/// Dégâts d'un poing nu.
const FIST: f32 = 2.0;
/// L'écart de hauteur au-delà duquel une cible est hors d'atteinte, même juste au-dessus.
const CLIMB: f32 = 250.0;
/// D'où un habitant regarde, au-dessus de ses pieds : entre l'œil d'un homme et celui d'un gecko.
const EYE: f32 = 64.0;

/// Ce qu'un habitant a pour se battre, lu une fois dans ses records.
#[derive(Debug, Clone, PartialEq)]
struct Attack {
    /// L'arme, ou 0 pour les crocs et les poings.
    weapon: u32,
    damage: f32,
    projectiles: u32,
    reach: f32,
    interval: f32,
    sound: u32,
    ranged: bool,
    name: String,
}

/// Ce que le moteur retient des combats en cours.
#[derive(Debug, Default)]
pub(crate) struct Hostiles {
    attacks: HashMap<u32, Attack>,
    /// Temps avant le prochain coup de chacun.
    cooldowns: HashMap<u32, f32>,
    /// Ceux qui poursuivent leur cible.
    chasing: HashSet<u32>,
    /// Temps avant le prochain repérage.
    look: f32,
}

impl Hostiles {
    fn attack(&mut self, contents: &EsmContents, reference: u32) -> &Attack {
        self.attacks.entry(reference).or_insert_with(|| attack_of(contents, reference))
    }
}

impl App {
    /// Les combats d'une image : qui repère le joueur, qui le poursuit, qui frappe.
    pub(crate) fn tick_hostiles(&mut self, dt: f32) {
        if !self.world_loaded || dt <= 0.0 {
            return;
        }
        let player = self.scene.machine.player_form();
        // En vol libre, le joueur n'est plus une cible : c'est un outil de mise au point.
        let exposed = self.player.mode == Mode::FirstPerson && self.character.health > 0.0;
        let chest = {
            let feet = self.player.feet;
            [feet[0], feet[1], feet[2] + self.scene.movement.eye_height * 0.75]
        };
        let residents = self.residents();

        self.hostiles.look -= dt;
        if exposed && self.hostiles.look <= 0.0 {
            self.hostiles.look = LOOK_EVERY;
            for &(reference, feet) in &residents {
                let machine = &self.scene.machine;
                if self.hidden.contains(&reference)
                    || !machine.can_target(reference)
                    || machine.combat_target(reference).is_some()
                    || !machine.hostile_to_player(reference)
                    || distance(feet, chest) > SIGHT
                    || !self.in_sight(raise(feet), chest)
                {
                    continue;
                }
                self.scene.machine.start_combat(reference, player);
            }
        }

        let mut still: HashSet<u32> = HashSet::new();
        for (actor, target) in self.scene.machine.fighters() {
            // Pas ici : il se battra quand on le retrouvera.
            let Some(&(_, feet)) = residents.iter().find(|(r, _)| *r == actor) else { continue };
            still.insert(actor);
            let aim = match target == player {
                true => exposed.then_some(chest),
                false => residents
                    .iter()
                    .find(|(r, _)| *r == target)
                    .filter(|_| self.scene.machine.can_target(target))
                    .map(|&(_, at)| [at[0], at[1], at[2] + EYE]),
            };
            let Some(aim) = aim.filter(|&aim| distance(feet, aim) <= GIVE_UP) else {
                self.scene.machine.stop_combat(actor);
                self.calm(actor);
                continue;
            };
            let attack = self.hostiles.attack(&self.scene.contents, actor).clone();
            let cooldown = self.hostiles.cooldowns.entry(actor).or_insert(attack.interval * 0.5);
            *cooldown -= dt;
            // L'allonge se compte au sol : le torse visé est plus haut que les crocs d'un gecko,
            // et la distance en trois dimensions le ferait venir se coller aux jambes.
            let reach = flat(feet, aim) <= attack.reach && (aim[2] - feet[2]).abs() <= CLIMB;
            if reach && self.in_sight(raise(feet), aim) {
                if self.hostiles.chasing.remove(&actor)
                    && let Some(cast) = self.scene.cast_here()
                {
                    cast.hunt(actor, None);
                }
                let facing = self.scene.cast_here().is_some_and(|cast| cast.face(actor, aim, dt));
                if facing && self.hostiles.cooldowns[&actor] <= 0.0 {
                    self.hostiles.cooldowns.insert(actor, attack.interval);
                    self.strike(actor, target, &attack, feet, aim);
                }
            } else {
                // La cible bouge : le but de la poursuite la suit à chaque image.
                self.hostiles.chasing.insert(actor);
                // Le but est aux pieds de la cible, pas à son torse.
                let ground = if target == player { self.player.feet[2] } else { aim[2] - EYE };
                let goal = [aim[0], aim[1], ground];
                if let Some(cast) = self.scene.cast_here() {
                    cast.hunt(actor, Some(goal));
                }
            }
        }
        // Ceux qui ne se battent plus oublient leur poursuite et leur cadence.
        self.hostiles.cooldowns.retain(|actor, _| still.contains(actor));
        let gone: Vec<u32> = self.hostiles.chasing.iter().filter(|a| !still.contains(a)).copied().collect();
        for actor in gone {
            self.calm(actor);
        }
        self.apply_script_effects();
    }

    /// Un habitant qui cesse le combat s'arrête là où il est.
    pub(crate) fn calm(&mut self, actor: u32) {
        if self.hostiles.chasing.remove(&actor)
            && let Some(cast) = self.scene.cast_here()
        {
            cast.hunt(actor, None);
        }
    }

    /// Rien de solide entre ces deux points.
    fn in_sight(&self, from: [f32; 3], to: [f32; 3]) -> bool {
        let far = distance(from, to);
        if far < 1.0 {
            return true;
        }
        let direction = [(to[0] - from[0]) / far, (to[1] - from[1]) / far, (to[2] - from[2]) / far];
        self.scene.solid().ray(from, direction, far).is_none_or(|hit| hit >= far - 16.0)
    }

    /// Un coup de `actor` sur `target`.
    fn strike(&mut self, actor: u32, target: u32, attack: &Attack, feet: [f32; 3], aim: [f32; 3]) {
        self.audio.play_at(attack.sound, feet);
        if attack.ranged {
            self.resident_muzzle(raise(feet), aim);
        }
        let far = flat(feet, aim);
        let chance = match attack.ranged {
            true => (0.9 - far / (2.0 * attack.reach)).clamp(0.2, 0.9),
            false => 0.75,
        };
        let seed = self.scene.machine.clock().to_bits() ^ actor.rotate_left(13);
        let landed = (0..attack.projectiles).filter(|&shot| roll(seed, shot) < chance).count() as f32;
        let damage = attack.damage * landed;
        let player = self.scene.machine.player_form();
        if damage <= 0.0 {
            println!("[Combat] {} manque {}.", attack.name, if target == player { "le joueur" } else { "sa cible" });
            return;
        }
        if target != player {
            // Projectile par projectile : l'armure de la cible retient sa part de chacun, et une
            // décharge de chevrotine ne se résume pas à une seule grosse balle.
            for _ in 0..landed as u32 {
                self.scene.machine.strike(target, actor, attack.weapon, attack.damage);
            }
            self.resident_wound(aim, raise(feet));
            return;
        }
        let character = &mut self.character;
        character.health = (character.health - damage).max(0.0);
        println!(
            "[Combat] {} vous touche : {damage} PV, il vous en reste {}/{}.",
            attack.name, character.health, character.max_health
        );
        self.scene.machine.sync_health(self.character.level, self.character.health, self.character.max_health);
        // À zéro, c'est `death` qui prend la suite, à l'image suivante.
    }
}

/// Ce que cet habitant a pour se battre : l'arme de son inventaire, ou ses crocs.
fn attack_of(contents: &EsmContents, reference: u32) -> Attack {
    let actor = contents.bases.get(&reference).and_then(|&base| contents.resolved_actor(base));
    let name = actor.as_ref().map(|a| a.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{reference:08X}"));
    let bare = |damage: f32, name: String| Attack {
        weapon: 0, damage, projectiles: 1, reach: REACH, interval: MELEE_INTERVAL, sound: 0, ranged: false, name,
    };
    let Some(actor) = actor else { return bare(FIST, name) };
    if actor.creature {
        let bite = actor.stats.map_or(0, |s| s.attack_damage).max(1);
        return bare(f32::from(bite), name);
    }
    // Les armes de l'inventaire, déroulées comme les vêtements : une arme à feu d'abord, sinon
    // une arme blanche. Grenades et mines restent dans la poche.
    let weapons: Vec<u32> = actor
        .inventory
        .iter()
        .flat_map(|&item| contents.unroll_item(item, reference))
        .filter(|item| contents.weapons.contains_key(item))
        .collect();
    let kind = |form: &u32| Stance::of_weapon(contents.weapons[form].anim_type);
    let gun = |form: &&u32| {
        matches!(kind(form), Stance::Pistol | Stance::Rifle | Stance::RifleAutomatic | Stance::Handle | Stance::Launcher)
    };
    let blade = |form: &&u32| matches!(kind(form), Stance::OneHandMelee | Stance::TwoHandMelee);
    let chosen = weapons.iter().find(gun).or_else(|| weapons.iter().find(blade));
    let Some(&form) = chosen else { return bare(FIST, name) };
    let weapon = &contents.weapons[&form];
    let ranged = gun(&&form);
    Attack {
        weapon: form,
        damage: weapon.damage.max(1.0),
        projectiles: weapon.projectiles.max(1),
        reach: match ranged {
            true if weapon.max_range > 0.0 => weapon.max_range.min(4_000.0),
            true => DEFAULT_RANGE,
            false => MELEE_REACH,
        },
        interval: match weapon.shots_per_second > 0.0 {
            true => (1.0 / weapon.shots_per_second).max(AIMING),
            false => MELEE_INTERVAL,
        },
        sound: if weapon.sound_3d != 0 { weapon.sound_3d } else { weapon.sound_2d },
        ranged,
        name,
    }
}

/// Les yeux d'un habitant debout sur `feet`.
fn raise(feet: [f32; 3]) -> [f32; 3] {
    [feet[0], feet[1], feet[2] + EYE]
}

fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Un tirage dans [0, 1[, reproductible : la graine du coup, le rang du projectile.
fn roll(seed: u32, shot: u32) -> f32 {
    let mut x = u64::from(seed) ^ (u64::from(shot) + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ (x >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{Actor, ActorStats, Weapon};

    #[test]
    fn a_creature_bites_with_its_own_damage() {
        let mut contents = EsmContents::default();
        contents.bases.insert(0x10, 0x20);
        let stats = ActorStats { base_health: 20, attack_damage: 5, ..Default::default() };
        contents.actors.insert(0x20, Actor { creature: true, stats: Some(stats), name: "Gecko".into(), ..Default::default() });
        let attack = attack_of(&contents, 0x10);
        assert_eq!((attack.weapon, attack.damage, attack.reach, attack.ranged), (0, 5.0, REACH, false));
    }

    #[test]
    fn a_person_shoots_with_the_gun_he_carries() {
        let mut contents = EsmContents::default();
        contents.bases.insert(0x10, 0x20);
        contents.actors.insert(0x20, Actor { inventory: vec![0x30, 0x31], name: "Sunny".into(), ..Default::default() });
        contents.weapons.insert(0x30, Weapon { anim_type: 1, damage: 10.0, ..Default::default() });
        contents.weapons.insert(0x31, Weapon { anim_type: 5, damage: 18.0, shots_per_second: 2.0, max_range: 9_000.0, ..Default::default() });
        let attack = attack_of(&contents, 0x10);
        assert_eq!(attack.weapon, 0x31, "le fusil passe avant le couteau");
        assert_eq!((attack.damage, attack.reach, attack.interval), (18.0, 4_000.0, AIMING));
        assert!(attack.ranged);
    }

    #[test]
    fn rolls_are_spread_and_reproducible() {
        let draws: Vec<f32> = (0..1000).map(|shot| roll(42, shot)).collect();
        assert!(draws.iter().all(|d| (0.0..1.0).contains(d)));
        let below = draws.iter().filter(|&&d| d < 0.5).count();
        assert!((400..600).contains(&below), "{below}");
        assert_eq!(roll(42, 7), roll(42, 7));
    }
}
