//! Les armes du joueur : les équiper, les sortir, recharger, tirer.
//!
//! Le premier tir que le jeu demande est celui des bouteilles de Sunny Smiles, à la sortie de
//! chez Doc Mitchell : trois bouteilles de salsepareille sur une barrière, qu'un script compte
//! quand une balle les touche (`OnHitWith`). Ce module fait partir cette balle.
//!
//! **Le tir est instantané.** Une balle du jeu vole à des dizaines de milliers d'unités par
//! seconde (`PROJ`, `DATA`) : à la portée d'un tutoriel, elle arrive dans l'image où elle part.
//! On lance donc un rayon depuis l'œil, le long du regard écarté de la dispersion de l'arme, et
//! le premier obstacle rencontré l'arrête : le décor solide, un objet qu'on pourrait prendre, ou
//! quelqu'un. La machine reçoit un impact par projectile et applique les dégâts de l'arme.

use crate::App;
use crate::formats::esm::{ItemKind, Weapon, vats::Part};
use crate::render::camera::vec3_dot;
use std::collections::HashMap;
use crate::game::script::point;

/// Cadence d'une arme dont le record ne dit rien : un tir par tiers de seconde.
const DEFAULT_INTERVAL: f32 = 0.33;
/// Portée du rayon d'un tir. Le jeu laisse voler ses balles bien au-delà de `DNAM`+48, qui ne
/// borne que la décroissance des dégâts ; 8 000 unités, c'est plus loin que ce que la brume
/// laisse voir dans la Mojave.
const SHOT_RANGE: f32 = 8_000.0;
/// Demi-largeur d'un habitant vu par une balle, et hauteur de sa tête.
const BODY_RADIUS: f32 = 24.0;
const BODY_HEIGHT: f32 = 128.0;

/// Ce que la détente devient d'une image à l'autre.
#[derive(Debug, Default)]
pub(crate) struct Trigger {
    /// Le bouton est tenu : une arme automatique continue de tirer.
    held: bool,
    /// Temps avant le prochain tir possible.
    cooldown: f32,
    /// Temps de rechargement restant.
    reloading: f32,
}

/// Ce qu'une balle a touché.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Struck {
    /// Une référence : un objet, ou quelqu'un.
    Reference(u32, f32),
    /// Le décor, à cette distance : la normale de la face touchée, tournée vers le tireur, et
    /// la matière Havok quand c'est le relief (une coque du décor n'en porte pas).
    Scenery(f32, [f32; 3], Option<u8>),
    Nothing,
}

impl App {
    /// L'arme équipée et son record, s'il y en a une.
    fn weapon(&self) -> Option<(u32, Weapon)> {
        let form = self.scene.machine.player().weapon;
        let weapon = self.scene.contents.weapons.get(&form)?.clone();
        Some((form, weapon))
    }

    /// Entrée sur une ligne de l'onglet « Objets » du Pip-Boy : une arme s'équipe, ou se range
    /// si on la tenait déjà ; un remède, de la nourriture ou un livre se prend. Rend `true` si la touche a servi.
    pub(crate) fn pipboy_use(&mut self) -> bool {
        let view = self.menu.pipboy_view();
        if view.tab != 1 || !self.world_loaded {
            return false;
        }
        let kind = crate::formats::esm::ITEM_KINDS[view.sub.min(crate::formats::esm::ITEM_KINDS.len() - 1)];
        if !matches!(kind, ItemKind::Weapon | ItemKind::Apparel | ItemKind::Aid) {
            return false;
        }
        let carried = crate::game::pipboy::Carried {
            contents: &self.scene.contents,
            player: self.scene.machine.player(),
            quests: self.scene.machine.quests(),
        };
        let Some(line) = carried.lines(kind).get(view.row).cloned() else { return false };
        if kind == ItemKind::Aid {
            return self.take(line.form);
        }
        if kind == ItemKind::Apparel {
            match self.scene.machine.player().worn.contains(&line.form) {
                true => self.scene.machine.take_off(line.form),
                false => _ = self.scene.machine.wear(line.form),
            }
            self.audio.play_interface("uiitemsclothingup");
            println!("[Joueur] {} : seuil de dégâts {}.", line.name, self.scene.machine.player_threshold());
            return true;
        }
        let current = self.scene.machine.player().weapon;
        match current == line.form {
            true => {
                self.scene.machine.equip_weapon(0);
                self.audio.play_interface("uiitemgunssmallup");
                println!("[Armes] {} rangé.", line.name);
            }
            false => {
                self.scene.machine.equip_weapon(line.form);
                self.reload_now();
                let sound = self.scene.contents.weapons.get(&line.form).map_or(0, |w| w.sound_equip);
                match sound {
                    0 => self.audio.play_interface("uiitemgunssmallup"),
                    sound => self.audio.play_at(sound, self.player.feet),
                }
                println!("[Armes] {} en main, {} balle(s) au chargeur.", line.name, self.scene.machine.player().clip);
            }
        }
        self.trigger = Trigger::default();
        true
    }

    /// `equipitem <objet>` : l'arme ou la tenue doit être dans le sac, comme pour la prendre au Pip-Boy.
    pub(crate) fn equip_command(&mut self, name: Option<&str>) -> String {
        if !self.world_loaded {
            return "Aucune partie en cours.".into();
        }
        let Some(name) = name else {
            self.scene.machine.equip_weapon(0);
            return "Arme rangée.".into();
        };
        let contents = &self.scene.contents;
        let form = contents
            .forms_by_name
            .get(&name.to_lowercase())
            .copied()
            .or_else(|| u32::from_str_radix(name.trim_start_matches("0x"), 16).ok())
            .filter(|form| contents.weapons.contains_key(form) || contents.armors.contains_key(form));
        let Some(form) = form else { return format!("'{name}' n'est ni une arme ni une tenue.") };
        if self.scene.machine.player().inventory.get(&form).copied().unwrap_or(0) <= 0 {
            return format!("'{name}' n'est pas dans le sac : additem {name} d'abord.");
        }
        if self.scene.machine.wear(form) {
            let label = self.scene.contents.names.get(&form).cloned().unwrap_or_default();
            return format!("{label} sur vous, seuil de dégâts {}.", self.scene.machine.player_threshold());
        }
        self.scene.machine.equip_weapon(form);
        self.reload_now();
        self.trigger = Trigger::default();
        let label = self.scene.contents.names.get(&form).cloned().unwrap_or_default();
        format!("{label} en main, {} balle(s) au chargeur.", self.scene.machine.player().clip)
    }

    /// Le chargeur se remplit d'un coup, sans attendre : à l'équipement, et en fin de
    /// rechargement.
    fn reload_now(&mut self) {
        self.scene.machine.reload();
    }

    /// R : sort l'arme rangée, ou recharge celle qu'on tient.
    pub(crate) fn ready_or_reload(&mut self) {
        let Some((_, weapon)) = self.weapon() else { return };
        if !self.scene.machine.player().weapon_out {
            self.scene.machine.set_weapon_out(true);
            self.audio.play_at(weapon.sound_equip, self.player.feet);
            return;
        }
        self.start_reload(&weapon);
    }

    fn start_reload(&mut self, weapon: &Weapon) {
        let player = self.scene.machine.player();
        let held = player.inventory.get(&weapon.ammo).copied().unwrap_or(0);
        if player.clip >= weapon.clip || held <= 0 || self.trigger.reloading > 0.0 {
            return;
        }
        let form = self.scene.machine.player().weapon;
        let speed = self.scene.machine.through_perks(point::RELOAD_SPEED, 1.0, form, 0).max(0.1);
        self.trigger.reloading = (weapon.reload_time / speed).max(0.5);
        self.viewmodel.reload();
    }

    /// Le bouton de tir change d'état.
    pub(crate) fn trigger(&mut self, pressed: bool) {
        if self.playback.is_some() {
            return;
        }
        let was = self.trigger.held;
        self.trigger.held = pressed;
        if pressed && !was {
            self.fire();
        }
    }

    /// Le temps passe pour la détente : cadence, rechargement, et le feu continu d'une arme
    /// automatique.
    pub(crate) fn tick_weapon(&mut self, dt: f32) {
        self.trigger.cooldown = (self.trigger.cooldown - dt).max(0.0);
        if self.trigger.reloading > 0.0 {
            self.trigger.reloading -= dt;
            if self.trigger.reloading <= 0.0 {
                self.trigger.reloading = 0.0;
                self.reload_now();
            }
        }
        if self.trigger.held && self.weapon().is_some_and(|(_, w)| w.automatic) {
            self.fire();
        }
    }

    /// Un coup de détente.
    fn fire(&mut self) {
        let Some((form, weapon)) = self.weapon() else { return };
        if !self.scene.machine.player().weapon_out {
            // Le premier clic sort l'arme, comme dans le jeu : on ne tire pas arme rangée.
            self.scene.machine.set_weapon_out(true);
            self.audio.play_at(weapon.sound_equip, self.player.feet);
            return;
        }
        if self.trigger.cooldown > 0.0 || self.trigger.reloading > 0.0 {
            return;
        }
        let Some(renderer) = self.renderer.as_ref() else { return };
        let camera = renderer.camera();
        let (eye, forward) = (camera.position, camera.forward());

        let uses_ammo = weapon.ammo != 0;
        if uses_ammo && !self.scene.machine.spend(weapon.ammo_use) {
            // Chargeur vide : le clic de la détente, puis le rechargement s'il reste de quoi.
            self.audio.play_at(weapon.sound_empty, eye);
            self.trigger.cooldown = DEFAULT_INTERVAL;
            self.start_reload(&weapon);
            return;
        }
        self.trigger.cooldown = match weapon.shots_per_second > 0.0 {
            true => 1.0 / weapon.shots_per_second,
            false => DEFAULT_INTERVAL,
        } / self.scene.machine.through_perks(point::ATTACK_SPEED, 1.0, form, 0).max(0.1);
        let spread = self.scene.machine.through_perks(point::SPREAD, weapon.min_spread, form, 0);
        let sound = if weapon.sound_2d != 0 { weapon.sound_2d } else { weapon.sound_3d };
        self.audio.play_at(sound, eye);
        self.viewmodel.fire();
        self.muzzle_flash(eye, forward);

        let player = self.scene.machine.player_form();
        // Un seul relevé par victime, même pour une décharge de chevrotine.
        let data = self.scene.contents.clone();
        let mut poses = HashMap::new();
        for shot in 0..weapon.projectiles {
            let direction = self.scatter(forward, spread, shot);
            let struck = self.trace(eye, direction);
            match struck {
                Struck::Reference(target, distance) => {
                    println!("[Armes] Touché : 0x{target:08X} à {distance:.0} unités.");
                    let damage = self.scene.machine.hit(target, player, form);
                    self.shove(target, std::array::from_fn(|k| eye[k] + direction[k] * distance), direction, form, damage);
                    if damage > 0. && !self.scene.machine.is_dead(target) {
                        let pose = poses.entry(target).or_insert_with(|| {
                            let base = self.scene.machine.base_of(target);
                            let body = data.resolved_actor(base).map(|actor| actor.body_data);
                            let mut pose = Vec::new();
                            if let Some(parts) = body.and_then(|id| data.body_parts.get(&id))
                                && let Some(cast) = self.scene.cast_here()
                            {
                                cast.visit_bones(eye, |who, position| {
                                    if who == target {
                                        pose.extend(parts.iter().filter_map(|part| Some((part, position(&part.bone)?))));
                                    }
                                });
                            }
                            pose
                        });
                        if let Some(part) = along_ray(eye, direction, pose) {
                            self.scene.machine.wound(target, part, damage, form, player);
                        }
                    }
                }
                Struck::Scenery(distance, ..) => println!("[Armes] Balle arrêtée par le décor à {distance:.0} unités."),
                Struck::Nothing => {}
            }
            self.show_impact(eye, direction, &struck);
        }
        self.apply_script_effects();
        // Le chargeur vidé par ce tir se recharge de lui-même, comme dans le jeu.
        if uses_ammo && self.scene.machine.player().clip < weapon.ammo_use {
            self.start_reload(&weapon);
        }
    }

    /// Écarte le regard de la dispersion de l'arme, au hasard mais de façon reproductible.
    ///
    /// `DNAM`+16 est en degrés, et c'est l'**angle total** du cône : un tir s'écarte donc d'au plus
    /// sa moitié. Le hasard vient d'un hachage de l'horloge de la machine et du rang du
    /// projectile, si bien que deux plombs d'une même cartouche ne partent pas ensemble.
    fn scatter(&self, forward: [f32; 3], spread: f32, shot: u32) -> [f32; 3] {
        if spread <= 0.0 {
            return forward;
        }
        let seed = (self.scene.machine.clock().to_bits() as u64) ^ (shot as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mix = |x: u64| {
            let x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((x ^ (x >> 31)) >> 40) as f32 / (1u64 << 24) as f32
        };
        let half = (spread * 0.5).to_radians();
        let angle = half * mix(seed).sqrt();
        let turn = std::f32::consts::TAU * mix(seed.wrapping_add(1));
        // Deux axes perpendiculaires au regard.
        let up = if forward[2].abs() < 0.99 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let side = normalize(cross(forward, up));
        let lift = cross(side, forward);
        let (s, c) = angle.sin_cos();
        normalize(std::array::from_fn(|k| forward[k] * c + (side[k] * turn.cos() + lift[k] * turn.sin()) * s))
    }

    /// Ce qu'un rayon rencontre en premier : le décor, un objet, ou quelqu'un.
    fn trace(&self, eye: [f32; 3], direction: [f32; 3]) -> Struck {
        self.trace_past(eye, direction, 0)
    }

    /// Le même rayon, qui ignore quelqu'un : la balle qu'on sait l'avoir manqué.
    pub(crate) fn trace_past(&self, eye: [f32; 3], direction: [f32; 3], spared: u32) -> Struck {
        // Le décor et, dehors, le relief : les deux arrêtent les balles. Le rayon contre les
        // triangles du terrain est celui d'Adamit0 (`CollisionWorld::ray_surface`).
        let ground = self.scene.relief();
        let wall = self.scene.solid().ray_surface(eye, direction, SHOT_RANGE, ground);
        let range = wall.map_or(SHOT_RANGE, |hit| hit.0);
        let hidden = &self.hidden;
        let mut best = self
            .scene
            .reachables()
            .shoot(eye, direction, range, &|form| form == spared || hidden.contains(&form) || !self.scene.machine.can_target(form))
            .map(|(form, distance)| (distance, form));

        // Les habitants : un cylindre debout, des pieds au sommet du crâne.
        for (reference, feet) in self.residents() {
            if reference == spared || hidden.contains(&reference) || !self.scene.machine.can_target(reference) {
                continue;
            }
            if let Some(distance) = hits_upright(eye, direction, feet, BODY_RADIUS, BODY_HEIGHT) {
                if distance <= range && best.is_none_or(|(d, _)| distance < d) {
                    best = Some((distance, reference));
                }
            }
        }
        match (best, wall) {
            (Some((distance, form)), _) => Struck::Reference(form, distance),
            (None, Some((distance, normal, material))) => Struck::Scenery(distance, normal, material),
            (None, None) => Struck::Nothing,
        }
    }

    /// Ce que le HUD affiche des munitions : « chargeur/réserve », ou rien sans arme à feu.
    pub(crate) fn ammo_readout(&self) -> Option<String> {
        let (_, weapon) = self.weapon()?;
        if weapon.ammo == 0 {
            return None;
        }
        let player = self.scene.machine.player();
        let reserve = player.inventory.get(&weapon.ammo).copied().unwrap_or(0).max(0);
        Some(format!("{}/{}", player.clip, reserve))
    }
}

/// La distance à laquelle un rayon entre dans un cylindre vertical posé sur `feet`.
fn hits_upright(eye: [f32; 3], direction: [f32; 3], feet: [f32; 3], radius: f32, height: f32) -> Option<f32> {
    // Dans le plan horizontal, le rayon contre un cercle ; puis la hauteur du point trouvé.
    let (dx, dy) = (direction[0], direction[1]);
    let (ox, oy) = (eye[0] - feet[0], eye[1] - feet[1]);
    let a = dx * dx + dy * dy;
    let inside_at = |t: f32| {
        let z = eye[2] + direction[2] * t - feet[2];
        (0.0..=height).contains(&z)
    };
    if a < 1e-8 {
        // Regard vertical : dedans ou pas du tout.
        return (ox * ox + oy * oy <= radius * radius).then_some(0.0).filter(|&t| inside_at(t));
    }
    let b = 2.0 * (ox * dx + oy * dy);
    let c = ox * ox + oy * oy - radius * radius;
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return None;
    }
    let root = disc.sqrt();
    let (near, far) = ((-b - root) / (2.0 * a), (-b + root) / (2.0 * a));
    [near.max(0.0), far].into_iter().find(|&t| t >= 0.0 && t <= far && inside_at(t))
}

/// Le cylindre du tir a déjà désigné la victime. On approche le membre
/// touché par l'os de visée le plus proche du rayon, sur la pose actuelle.
fn along_ray<'a>(eye: [f32; 3], dir: [f32; 3], pose: &[(&'a Part, [f32; 3])]) -> Option<&'a Part> {
    pose.iter().filter_map(|&(part, p)| {
        let v = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
        let t = vec3_dot(v, dir);
        let off = [v[0] - t * dir[0], v[1] - t * dir[1], v[2] - t * dir[2]];
        let d = vec3_dot(off, off);
        (t > 0. && d.is_finite()).then_some((d, part))
    }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, part)| part)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
    v.map(|x| x / length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impact_prefers_the_bone_on_the_ray_even_when_the_arm_is_closer_to_the_eye() {
        let head = Part { name: String::new(), bone: String::new(), root: String::new(),
            kind: 1, value: 25, health: 20, chance: 30, absolute: false };
        let arm = Part { value: 27, ..head.clone() };
        let bones = [(&arm, [50., 3., 1.]), (&head, [65., 1., 1.]), (&arm, [-1., 1., 1.])];
        let dir = [1., 0., 0.];
        assert_eq!(along_ray([1.; 3], dir, &bones), Some(&head));
        assert_eq!(along_ray([1., 3., 1.], dir, &bones), Some(&arm));
        assert_eq!(along_ray([66., 1., 1.], dir, &bones), None);
        assert_eq!(along_ray([0.; 3], dir, &[]), None);
    }

    #[test]
    fn a_ray_enters_an_upright_body_at_its_side() {
        let hit = hits_upright([0.0, 0.0, 100.0], [1.0, 0.0, 0.0], [500.0, 0.0, 0.0], 24.0, 128.0);
        assert!((hit.unwrap() - 476.0).abs() < 0.01);
        assert_eq!(hits_upright([0.0, 0.0, 300.0], [1.0, 0.0, 0.0], [500.0, 0.0, 0.0], 24.0, 128.0), None, "au-dessus de la tête");
        assert_eq!(hits_upright([0.0, 0.0, 100.0], [-1.0, 0.0, 0.0], [500.0, 0.0, 0.0], 24.0, 128.0), None, "dans le dos");
    }
}
