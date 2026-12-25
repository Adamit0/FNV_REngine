//! `PlaceAtMe` : faire venir quelqu'un ou quelque chose auprès d'une référence.
//!
//! Une explosion ou une mine naît sur place. Un habitant ou un objet prend le corps d'une doublure que
//! son lieu gardait prête : voir [`crate::formats::esm::summon`].

use super::*;
use crate::formats::esm::summon::Spares;

/// Un mort plus loin que ça ne se voit plus : sa doublure peut resservir.
const FORGOTTEN: f32 = 2_500.0;
/// Entre deux arrivants du même appel.
const ELBOW: f32 = 70.0;

#[derive(Default)]
pub(super) struct Summons {
    /// Ce qui explose, ou qui explosera.
    blasts: HashSet<u32>,
    spares: Arc<Spares>,
    /// Les doublures qui sont des habitants.
    people: HashSet<u32>,
}

impl Summons {
    pub(super) fn new(esm: &EsmContents) -> Self {
        let people = |base: &u32| esm.actors.contains_key(base) || esm.leveled_actors.contains_key(base);
        Self {
            blasts: esm.explosions.keys().chain(esm.charges.keys()).copied().collect(),
            people: esm.spares.iter().filter(|((_, base), _)| people(base)).flat_map(|(_, forms)| forms).copied().collect(),
            spares: esm.spares.clone(),
        }
    }
}

impl Machine {
    /// `[Qui.]PlaceAtMe base [combien] [distance] [direction]`. Rend le premier arrivé.
    pub(super) fn call_place(&mut self, on: u32, values: &[Value]) -> Value {
        let number = |i: usize, default: f32| values.get(i).map_or(default, |v| v.number());
        let base = values.first().copied().unwrap_or(Value::ZERO).form();
        let Some(mut at) = self.whereabouts(on).filter(|_| base != 0) else { return Value::Ref(0) };
        if on == self.player_form {
            at.yaw = self.now.facing;
        }
        // Devant, derrière, à gauche, à droite.
        let turn = match number(3, 0.0) as i32 {
            1 => std::f32::consts::PI,
            2 => -std::f32::consts::FRAC_PI_2,
            3 => std::f32::consts::FRAC_PI_2,
            _ => 0.0,
        };
        let (sin, cos) = (at.yaw + turn).sin_cos();
        let distance = number(2, 0.0);
        at.position = [at.position[0] + sin * distance, at.position[1] + cos * distance, at.position[2]];
        if self.summons.blasts.contains(&base) {
            self.effects.push(Effect::Blast { base, at });
            // Le script garde ce qu'il a posé : une mine se compare à zéro.
            return Value::Ref(base);
        }
        let Some(pool) = self.summons.spares.get(&(at.place, base)).cloned() else {
            println!("[Script] Personne n'attend {base:08X} en {:08X}.", at.place);
            return Value::Ref(0);
        };
        let mut first = 0;
        for n in 0..(number(1, 1.0) as usize).clamp(1, 16) {
            let Some(form) = self.free_spare(&pool, at.position) else { break };
            let person = self.summons.people.contains(&form);
            if person {
                self.renew(form);
                // En cercle : deux arrivants au même point se marcheraient dedans.
                let (sin, cos) = (n as f32 * 2.4).sin_cos();
                let off = ELBOW * (n as f32).sqrt();
                let position = [at.position[0] + cos * off, at.position[1] + sin * off, at.position[2]];
                let spot = esm::Standing { position, ..at };
                self.post(form, spot);
                self.effects.push(Effect::Moved { form, at: spot });
            }
            self.objects.insert(form, ObjectState { enabled: true, deleted: false });
            self.effects.push(Effect::Shown { form, visible: true });
            if first == 0 {
                first = form;
            }
            if !person {
                break;
            }
        }
        Value::Ref(first)
    }

    /// Le même depuis la console, devant le joueur.
    pub fn summon_near_player(&mut self, base: u32, count: u32, distance: f32, facing: f32, here: u32, feet: [f32; 3]) -> u32 {
        (self.now.facing, self.now.here, self.now.player) = (facing, here, feet);
        let values = [Value::Ref(base), Value::Number(count as f32), Value::Number(distance)];
        self.call_place(self.player_form, &values).form()
    }

    /// La doublure la mieux placée : une qui n'a jamais servi, sinon une qu'un script a retirée, sinon
    /// un mort hors de vue.
    fn free_spare(&self, pool: &[u32], near: [f32; 3]) -> Option<u32> {
        let rank = |form: u32| {
            let state = self.objects.get(&form);
            match state {
                Some(state) if state.deleted => Some(1),
                Some(state) if state.enabled => {
                    let far = self.place_of(form) != Some(self.now.here)
                        || self.where_is(form).is_none_or(|at| distance(at, self.now.player) > FORGOTTEN);
                    (self.is_dead(form) && far).then_some(2)
                }
                _ if self.posts.contains_key(&form) => Some(1),
                _ => Some(0),
            }
        };
        let gap = |form: u32| self.dwell(form).map_or(0.0, |at| distance(at, near));
        pool.iter()
            .filter_map(|&form| Some((rank(form)?, gap(form), form)))
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
            .map(|(.., form)| form)
    }

    fn dwell(&self, form: u32) -> Option<[f32; 3]> {
        self.instance(form).map(|i| i.position).or_else(|| self.places.get(&form).map(|at| at.position))
    }

    /// Rend une doublure à l'état neuf : ses blessures, son sac et la mémoire de son script d'avant ne
    /// sont pas à celui qui arrive.
    fn renew(&mut self, form: u32) {
        self.stop_combat(form);
        self.combat.health.remove(&form);
        self.combat.dealt.remove(&form);
        self.combat.limbs.remove(&form);
        self.ledger.maimed.remove(&form);
        self.forget_bag(form);
        self.forget_style(form);
        self.memory.remove(&form);
        self.last_run.remove(&form);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arena() -> (Machine, u32) {
        let mut esm = EsmContents::default();
        esm.actors.insert(0x50, Default::default());
        esm.spares = Arc::new([((9, 0x50), vec![0xFF00_0001, 0xFF00_0002])].into());
        esm.explosions.insert(0x60, Default::default());
        let mut machine = Machine::load(&esm);
        machine.post(0x40, esm::Standing { place: 9, position: [100.0, 0.0, 0.0], yaw: 0.0 });
        machine.now.here = 1;
        (machine, 0x40)
    }

    #[test]
    fn an_understudy_steps_in_and_is_used_once() {
        let (mut m, marker) = arena();
        let base = Value::Ref(0x50);
        let first = m.call_place(marker, &[base]).form();
        assert!(first >> 24 == 0xFF && m.is_present(first) && m.is_at(first, 9));
        // La place est devant, à la distance demandée.
        let second = m.call_place(marker, &[base, Value::Number(1.0), Value::Number(50.0), Value::Number(3.0)]).form();
        assert_ne!(first, second);
        let at = m.whereabouts(second).unwrap().position;
        assert!((at[0] - 150.0).abs() < 1e-3 && at[1].abs() < 1e-3, "{at:?}");
        assert_eq!(m.call_place(marker, &[base]).form(), 0, "tous sont là");
        // Un script retire le premier : sa doublure revient.
        m.objects.get_mut(&first).unwrap().deleted = true;
        assert_eq!(m.call_place(marker, &[base]).form(), first);
        assert!(m.is_present(first));
    }

    #[test]
    fn an_explosion_is_handed_to_the_world() {
        let (mut m, marker) = arena();
        m.effects.clear();
        m.call_place(marker, &[Value::Ref(0x60)]);
        assert!(matches!(m.effects[..], [Effect::Blast { base: 0x60, at }] if at.place == 9 && at.position[0] == 100.0));
        // Sans repère connu, il n'y a rien à poser.
        assert_eq!(m.call_place(0x41, &[Value::Ref(0x60)]).form(), 0);
    }
}
