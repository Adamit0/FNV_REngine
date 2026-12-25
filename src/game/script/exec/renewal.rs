//! Les lieux qui se refont en l'absence du joueur : voir [`esm::renewal`].

use super::*;
use crate::formats::esm::renewal::{plot_at, Plot, Site};

/// Combien de carrés le jeu garde vivants de chaque côté du joueur (`uGridsToLoad` vaut 5).
const REACH: i32 = 2;

/// Le jour où le joueur a quitté chaque lieu.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Absences {
    #[serde(with = "pairs")]
    left: HashMap<Plot, f32>,
    /// Ceux où il est en ce moment : on ne refait pas un lieu sous ses yeux, même s'il y dort trois jours.
    #[serde(skip)]
    around: Vec<Plot>,
}

/// Une clé à trois nombres ne s'écrit pas telle quelle dans une sauvegarde.
pub(super) mod pairs {
    use super::{HashMap, Plot};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(map: &HashMap<Plot, f32>, to: S) -> Result<S::Ok, S::Error> {
        map.iter().map(|(&plot, &day)| (plot, day)).collect::<Vec<_>>().serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<HashMap<Plot, f32>, D::Error> {
        Ok(Vec::<(Plot, f32)>::deserialize(from)?.into_iter().collect())
    }
}

impl Machine {
    /// Note les lieux où est le joueur, et refait ceux qu'il retrouve après trois jours.
    pub(super) fn tick_renewal(&mut self) {
        let (here, today) = (self.now.here, self.now.days);
        let around: Vec<Plot> = match here == 0 || self.open_worlds.contains(&here) {
            true => {
                let (_, x, y) = plot_at(here, self.now.player);
                (-REACH..=REACH).flat_map(|dx| (-REACH..=REACH).map(move |dy| (here, x + dx, y + dy))).collect()
            }
            false => vec![(here, 0, 0)],
        };
        let days = self.settings.get("ihourstorespawncell").copied().unwrap_or(72.0) / 24.0;
        let sites = self.renewal.clone();
        for plot in around.iter().filter(|plot| sites.sites.contains_key(plot)) {
            let since = self.absences.left.insert(*plot, today);
            if !self.absences.around.contains(plot) && since.is_some_and(|since| today - since >= days) {
                self.refresh(*plot, &sites.sites[plot]);
            }
        }
        self.absences.around = around;
    }

    fn refresh(&mut self, plot: Plot, sites: &[Site]) {
        let mut back = 0;
        for site in sites {
            match *site {
                Site::Chest(form) => {
                    self.forget_content(form);
                    self.gear.stowed.remove(&form);
                }
                Site::Resident(form, home) => {
                    let fell = self.is_dead(form) && self.is_enabled(form);
                    if fell {
                        self.resurrect(form);
                    }
                    // Celui que le plugin pose déjà mort le reste.
                    if fell && !self.is_dead(form) {
                        self.forget_bag(form);
                        self.forget_style(form);
                        self.post(form, home);
                        self.effects.push(Effect::Moved { form, at: home });
                        back += 1;
                    }
                }
                Site::Scripted(form) => _ = self.fire(form, &Event::OnReset, 0),
            }
        }
        let open = plot.0 == 0 || self.open_worlds.contains(&plot.0);
        self.mend_wrecks(|site| if open { plot_at(site.place, site.position) == plot } else { site.place == plot.0 });
        println!("[Renouveau] Le lieu {plot:X?} s'est refait : {} chose(s), {back} revenant(s).", sites.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUSH: u32 = 0x500;
    const CHEST: u32 = 0x600;
    const RAIDER: u32 = 0x700;
    const HOME: esm::Standing = esm::Standing { place: 0x42, position: [1.0, 2.0, 3.0], yaw: 0.5 };

    fn machine() -> Machine {
        let source = "scn Plante\nshort cueillie\nbegin OnActivate\nset cueillie to 1\nend\nbegin OnReset\nset cueillie to 0\nend";
        let script = esm::Script { editor_id: "Plante".into(), kind: esm::ScriptKind::Object, source: source.into(), variables: vec![], indices: vec![] };
        let stats = esm::ActorStats { base_health: 8, endurance: 1, level: 1, ..Default::default() };
        let mut contents = EsmContents::default();
        contents.bases.extend([(BUSH, 0x50), (RAIDER, 0x70)]);
        contents.object_scripts.insert(0x50, 0x900);
        contents.scripts.insert(0x900, script);
        contents.actors.insert(0x70, esm::Actor { stats: Some(stats), ..Default::default() });
        let mut renewal = esm::renewal::Renewal::default();
        renewal.sites.insert((0x42, 0, 0), vec![Site::Scripted(BUSH), Site::Chest(CHEST), Site::Resident(RAIDER, HOME)]);
        contents.renewal = Arc::new(renewal);
        let mut m = Machine::load(&contents);
        m.place(&esm::Reference { form_id: BUSH, base_id: 0x50, cell_form: 0x42, scale: 1.0, count: 1, ..Default::default() }, 0x900);
        m
    }

    fn at(day: f32, here: u32) -> Frame {
        Frame { days: day, here, ..Frame::default() }
    }

    #[test]
    fn a_place_renews_after_three_days_away_but_not_under_the_players_eyes() {
        let mut m = machine();
        let spoil = |m: &mut Machine| {
            m.fire(BUSH, &Event::OnActivate, 0);
            m.content(CHEST, &[(9, 1)]);
            m.take_from(CHEST, 9, 1);
            m.combat.health.insert(RAIDER, 0.0);
        };
        let spoiled = |m: &Machine| (m.variable(BUSH, 0) == Value::Number(1.0), m.is_emptied(CHEST), m.is_dead(RAIDER));
        m.tick(at(1.0, 0x42));
        spoil(&mut m);
        // Trois jours sur place, puis deux jours dehors : rien ne change.
        m.tick(at(4.5, 0x42));
        m.tick(at(4.6, 0));
        m.tick(at(6.5, 0x42));
        assert_eq!(spoiled(&m), (true, true, true));

        m.tick(at(6.6, 0));
        let saved = serde_json::to_string(&m.snapshot()).unwrap();
        m.restore(serde_json::from_str(&saved).unwrap());
        m.drain_effects();
        m.tick(at(9.6, 0x42));
        assert_eq!(spoiled(&m), (false, false, false));
        assert!(m.drain_effects().iter().any(|e| matches!(e, Effect::Moved { form: RAIDER, at } if *at == HOME)));
    }
}
