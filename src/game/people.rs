//! Qui habite la zone, et lesquels sont assez près pour qu'on les anime vraiment.
//!
//! Le worldspace compte sept cents habitants. Leur donner à tous une peau déformée image par image
//! demanderait 182 Mo de mémoire vidéo et dix mille lots de dessin supplémentaires — mesuré — pour
//! un résultat que personne ne verrait : à deux cents mètres, un figurant fait six pixels de haut.
//!
//! La règle est donc la même que pour la physique : on borne le travail à un voisinage du joueur.
//! Les habitants proches montent **sur scène**, où chacun reçoit sa propre géométrie et sa propre
//! horloge ; les autres restent la statue instanciée que le chargement a posée. Le coût par image
//! ne dépend alors plus du nombre d'habitants de la Mojave, mais de la taille de la scène.
//!
//! Le déplacement obéit à la même borne, en plus large : c'est ici que les paquets d'IA du plugin,
//! une fois traduits en occupations, font marcher les gens sur le plan de marche du module
//! [`crate::game::navigation`].

use crate::game::navigation::Navigation;

/// Rayon d'entrée en scène, en unités du jeu — une trentaine de mètres.
///
/// Au-delà, la poitrine qui se soulève ne couvre plus un pixel. C'est aussi, à peu près, la
/// distance à laquelle le jeu d'origine laisse engager une conversation.
pub const STAGE_RADIUS: f32 = 2048.0;

/// Nombre maximal d'habitants animés en même temps.
///
/// Il borne à la fois le téléversement par image et le nombre d'emplacements de rendu réservés au
/// chargement. Douze suffisent : c'est plus que ce qu'un lieu habité de la Mojave rassemble en un
/// même point, la plus grande foule du jeu de base étant celle du Strip.
pub const STAGE_SIZE: usize = 12;

/// Marge de sortie : un habitant déjà en scène y reste jusqu'à un rayon un peu plus large.
///
/// Sans elle, celui qui se tient pile à la frontière entrerait et sortirait à chaque image, et
/// chaque bascule coûte un téléversement complet de sa géométrie — le contraire de ce qu'on
/// cherche en bornant la scène.
const STAGE_HYSTERESIS: f32 = 1.15;

/// Rayon dans lequel un habitant vaque à ses occupations, en unités du jeu — deux cellules.
///
/// Plus large que la scène : un patrouilleur doit avoir eu le temps de s'éloigner de sa marque
/// avant qu'on le voie, sinon tout le monde a l'air de se mettre en route à l'instant où le
/// joueur arrive. Mais borné quand même, parce que rien ne justifie de calculer les allées et
/// venues de sept cents personnes dont on ne verra jamais que douze.
pub const LIVE_RADIUS: f32 = 8192.0;

/// Distance en deçà de laquelle on considère un point du chemin atteint, en unités.
const ARRIVED: f32 = 24.0;

/// Vitesse de rotation sur place, en radians par seconde.
///
/// Un demi-tour prend donc un peu plus d'une seconde. Tourner instantanément se remarque
/// immédiatement : le personnage pivote d'un bloc à chaque virage du chemin.
const TURN_RATE: f32 = 2.8;

/// Écart de cap au-delà duquel on tourne sur place au lieu d'avancer, en radians.
const FACING: f32 = 0.6;

/// Ce qu'un habitant fait de son temps.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Errand {
    /// Rien : il tient sa marque. C'est le cas de la garde, du dialogue, et de tout paquet dont
    /// le lieu ne se résout pas.
    #[default]
    Still,
    /// Il vaque autour d'un point, dans un rayon donné.
    Sandbox { home: [f32; 3], radius: f32 },
    /// Il suit une route de marqueurs, et revient sur ses pas au bout si elle ne boucle pas.
    Patrol { markers: Vec<[f32; 3]>, next: usize, forward: bool, loops: bool },
}

/// Une occupation et l'heure à laquelle elle vaut.
///
/// Un habitant en porte une pile, dans l'ordre de priorité que le plugin donne à ses paquets, et
/// fait la première dont l'horaire est ouvert.
#[derive(Debug, Clone)]
pub struct Duty {
    pub hour: Option<f32>,
    pub duration: f32,
    pub errand: Errand,
}

impl Duty {
    /// Même règle que `esm::Package::on_duty`, dont elle est la copie côté jeu.
    fn on_duty(&self, hour: f32) -> bool {
        let Some(start) = self.hour else { return true };
        if self.duration <= 0.0 || self.duration >= 24.0 {
            return true;
        }
        (hour - start).rem_euclid(24.0) < self.duration
    }
}

/// Si un habitant est là, et en quel état : c'est ce que les scripts en ont décidé.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Presence {
    #[default]
    Here,
    /// Désactivé (`Disable`, ou désactivé au départ comme les geckos du tutoriel de Sunny
    /// Smiles) : ni dessiné, ni visé, ni mené.
    Absent,
    /// Mort, depuis tant de secondes : il ne bouge plus et s'effondre, puis reste au sol.
    Fallen(f32),
}

/// Un habitant, tel que le moteur le fait vivre.
#[derive(Debug, Clone)]
pub struct Person {
    /// Là, absent, ou mort. Voir [`Presence`].
    pub presence: Presence,
    /// Où il se tient, en coordonnées monde.
    pub position: [f32; 3],
    /// Vers où il regarde, en radians, comme la référence `ACHR` le donne.
    pub yaw: f32,
    /// Sa taille, en multiple de celle du modèle. Presque toujours 1, sauf les enfants.
    pub scale: f32,
    /// Tenue qu'il porte : rang dans le catalogue des corps.
    pub body: usize,
    /// Décalage de lecture de l'animation, propre à cet habitant.
    ///
    /// Deux gardes côte à côte qui respirent exactement ensemble se repèrent immédiatement, et
    /// c'est le premier défaut que trahit une foule animée par une seule séquence. Le décalage
    /// vient de leur identité, donc deux exécutions donnent la même scène.
    pub phase: f32,
    /// `true` pour une femme : les deux démarches du jeu sont dans deux fichiers.
    pub female: bool,
    /// Sa référence (`ACHR`) : c'est par elle que les scripts le désignent.
    pub reference: u32,
    /// Ce qu'il a à faire, par ordre de priorité décroissante.
    pub duties: Vec<Duty>,
    /// Ce qu'il fait en ce moment — une copie vivante de l'occupation retenue, dont la patrouille
    /// avance le compteur.
    errand: Errand,
    /// Rang de l'occupation retenue, ou `usize::MAX` s'il n'y en a aucune.
    doing: usize,
    /// Le chemin qui reste jusqu'au but, et où on en est dedans.
    path: Vec<[f32; 3]>,
    at: usize,
    /// Sa vitesse actuelle, en unités par seconde : c'est elle qui fond la marche dans le repos.
    pub speed: f32,
    /// Temps de pause restant avant de repartir, en secondes.
    wait: f32,
    /// Le triangle du plan de marche sur lequel il se tient.
    ground: Option<u32>,
    /// Graine propre, pour que ses tirages soient les siens et restent reproductibles.
    seed: u32,
}

impl Person {
    /// Fabrique un habitant, en tirant son décalage de lecture de sa place et de son identité.
    pub fn new(position: [f32; 3], yaw: f32, scale: f32, body: usize, identity: u32) -> Person {
        let seed = position
            .iter()
            .fold(identity, |acc, v| acc.wrapping_mul(2_654_435_761).wrapping_add(v.to_bits()));
        Person {
            presence: Presence::Here,
            position,
            yaw,
            scale,
            body,
            phase: (seed >> 8) as f32 / (1u32 << 24) as f32,
            female: false,
            reference: 0,
            duties: Vec::new(),
            errand: Errand::Still,
            doing: usize::MAX,
            path: Vec::new(),
            at: 0,
            speed: 0.0,
            wait: 0.0,
            ground: None,
            seed,
        }
    }

    /// Il est en train de marcher.
    pub fn is_walking(&self) -> bool {
        self.speed > 0.0
    }

    /// Lui donne une seule occupation, sur-le-champ : c'est ce que fait un paquet d'IA choisi
    /// par ses conditions, quand une quête l'envoie quelque part.
    pub fn direct(&mut self, errand: Errand) {
        self.duties = vec![Duty { hour: None, duration: 0.0, errand: errand.clone() }];
        self.doing = 0;
        self.errand = errand;
        self.path.clear();
        self.at = 0;
        self.wait = 0.0;
    }

    /// Reprend l'occupation qui vaut à cette heure-là, et dit si elle a changé.
    fn reconsider(&mut self, hour: f32) -> bool {
        let chosen = self.duties.iter().position(|duty| duty.on_duty(hour)).unwrap_or(usize::MAX);
        if chosen == self.doing {
            return false;
        }
        self.doing = chosen;
        self.errand = match self.duties.get(chosen) {
            Some(duty) => duty.errand.clone(),
            None => Errand::Still,
        };
        self.path.clear();
        self.at = 0;
        true
    }

    /// Avance d'un pas de temps à l'allure donnée, et dit s'il a bougé.
    fn walk(&mut self, nav: &Navigation, pace: f32, dt: f32) -> bool {
        if self.wait > 0.0 {
            self.wait -= dt;
            self.speed = 0.0;
            return false;
        }
        if self.at >= self.path.len() && !self.set_out(nav) {
            return false;
        }

        let goal = self.path[self.at];
        let to = [goal[0] - self.position[0], goal[1] - self.position[1]];
        let far = (to[0] * to[0] + to[1] * to[1]).sqrt();
        if far <= ARRIVED {
            self.at += 1;
            if self.at >= self.path.len() {
                self.arrive();
            }
            return true;
        }

        // Le modèle regarde son +Y : le lacet qui vise une direction est donc `atan2(x, y)`, et
        // non l'inverse. Voir `render::world::Cast::glance`, qui suit la même convention.
        let want = to[0].atan2(to[1]);
        let turn = (want - self.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        self.yaw += turn.clamp(-TURN_RATE * dt, TURN_RATE * dt);

        // Tant qu'il n'est pas à peu près face à son but, il tourne sur place : avancer de côté
        // ferait glisser un personnage qui marche droit devant lui.
        if turn.abs() > FACING {
            self.speed = 0.0;
            return true;
        }

        self.speed = pace;
        let step = (pace * dt).min(far);
        let (sin, cos) = self.yaw.sin_cos();
        let next = [self.position[0] + sin * step, self.position[1] + cos * step, self.position[2]];

        // Le sol du plan de marche fait loi : c'est lui qui porte les escaliers et les
        // passerelles, que le champ de hauteurs du terrain ignore.
        match self.ground.and_then(|from| nav.step(from, next)) {
            Some((triangle, height)) => {
                self.ground = Some(triangle);
                self.position = [next[0], next[1], height];
            }
            // Le pas sort du plan de marche : on ne le fait pas, et on se donne un autre but.
            None => {
                self.path.clear();
                self.at = 0;
                self.wait = 0.5;
                self.speed = 0.0;
            }
        }
        true
    }

    /// Se met en route vers un nouveau but, et dit s'il en a trouvé un.
    fn set_out(&mut self, nav: &Navigation) -> bool {
        self.path.clear();
        self.at = 0;
        if self.ground.is_none() {
            self.ground = nav.locate(self.position);
        }
        let Some(_) = self.ground else {
            self.errand = Errand::Still;
            return false;
        };

        self.seed = shuffle(self.seed);
        let goal = match &mut self.errand {
            Errand::Still => None,
            Errand::Sandbox { home, radius } => nav.stroll(*home, *radius, self.seed),
            Errand::Patrol { markers, next, forward, loops } => {
                let goal = markers.get(*next).copied();
                match (*forward, *loops) {
                    // Une route bouclée se parcourt toujours dans le même sens ; une route
                    // ouverte se refait à l'envers, faute de quoi le patrouilleur reviendrait à
                    // son point de départ en traversant tout ce qu'il a déjà parcouru.
                    (true, true) => *next = (*next + 1) % markers.len().max(1),
                    (true, false) if *next + 1 < markers.len() => *next += 1,
                    (true, false) => *forward = false,
                    (false, _) if *next > 0 => *next -= 1,
                    (false, _) => *forward = true,
                }
                goal
            }
        };

        let Some(goal) = goal else {
            // Rien à viser : on ne réessaie pas à chaque image.
            self.wait = 2.0;
            return false;
        };
        match nav.route(self.position, goal) {
            Some(path) if !path.is_empty() => {
                self.path = path;
                true
            }
            // Le but est hors d'atteinte — de l'autre côté d'un îlot du plan de marche. On souffle
            // avant d'en tirer un autre plutôt que de recommencer un A* à chaque image.
            _ => {
                self.wait = 3.0;
                false
            }
        }
    }

    /// Arrivé au bout de son chemin : il souffle un peu avant de repartir.
    fn arrive(&mut self) {
        self.path.clear();
        self.at = 0;
        self.speed = 0.0;
        // De deux à six secondes, selon l'habitant : une foule qui repart toute en même temps se
        // voit autant qu'une foule qui respire à l'unisson.
        self.wait = 2.0 + self.phase * 4.0;
    }
}

/// La population de la zone, et le petit groupe qu'on anime réellement.
pub struct Crowd {
    people: Vec<Person>,
    /// Habitants en scène, par rang dans `people`, **triés**.
    ///
    /// Le tri n'est pas cosmétique : c'est lui qui permet de comparer la scène d'une image à
    /// l'autre sans dépendre de l'ordre dans lequel le tri par distance les a sortis, et donc de
    /// ne réinstaller la géométrie que quand la distribution change vraiment.
    on_stage: Vec<usize>,
    /// Temps écoulé, en secondes : c'est lui qui fait avancer toutes les séquences.
    clock: f32,
    /// Tampon du tri par distance, réutilisé d'une image à l'autre.
    ranked: Vec<(f32, usize)>,
    /// Heure de jeu à laquelle les occupations ont été distribuées la dernière fois.
    ///
    /// Les paquets d'un habitant ont des horaires : il dort la nuit, mange à midi, patrouille le
    /// reste du temps. On ne redistribue qu'au changement d'heure — soixante fois moins souvent
    /// qu'à chaque image, et sans que personne ne s'en aperçoive.
    hour: f32,
}

impl Crowd {
    pub fn new(people: Vec<Person>) -> Crowd {
        Crowd { people, on_stage: Vec::new(), clock: 0.0, ranked: Vec::new(), hour: f32::NAN }
    }

    pub fn people(&self) -> &[Person] {
        &self.people
    }

    /// Envoie l'habitant de cette référence vers `goal`, ou le fixe sur place.
    ///
    /// Quand le plan de marche ne mène pas au but — un marqueur posé sur un meuble, hors du
    /// maillage —, il y est posé directement : mieux vaut un pas de côté qu'un personnage qui
    /// reste planté et bloque la scène qui l'attend.
    pub fn direct(&mut self, reference: u32, goal: Option<[f32; 3]>, nav: &Navigation) -> bool {
        let Some(who) = self.people.iter_mut().find(|p| p.reference == reference && reference != 0) else {
            return false;
        };
        let Some(goal) = goal else {
            who.direct(Errand::Still);
            return true;
        };
        let walkable = nav.locate(who.position).is_some() && nav.route(who.position, goal).is_some();
        match walkable {
            true => who.direct(Errand::Patrol { markers: vec![goal], next: 0, forward: true, loops: false }),
            false => {
                who.position = goal;
                who.ground = None;
                who.direct(Errand::Still);
            }
        }
        true
    }

    /// Combien d'habitants ont une occupation qui les fait bouger.
    pub fn busy(&self) -> usize {
        self.people.iter().filter(|p| p.duties.iter().any(|d| d.errand != Errand::Still)).count()
    }

    /// Les habitants en scène, par rang dans `people`.
    pub fn on_stage(&self) -> &[usize] {
        &self.on_stage
    }

    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }

    /// Fait avancer l'horloge commune.
    pub fn advance(&mut self, dt: f32) {
        self.clock += dt;
        for person in self.people.iter_mut() {
            if let Presence::Fallen(since) = &mut person.presence {
                *since += dt;
            }
        }
    }

    /// Dit si l'habitant de ce rang est là et vivant, et rend `true` si son état a changé. Un mort
    /// garde son compte de secondes ; un absent qui revient repart vivant, ou déjà au sol s'il
    /// était mort.
    pub fn set_presence(&mut self, number: usize, present: bool, dead: bool) -> bool {
        let Some(person) = self.people.get_mut(number) else { return false };
        let next = match (present, dead, person.presence) {
            (false, _, _) => Presence::Absent,
            (true, true, Presence::Fallen(since)) => Presence::Fallen(since),
            // Mort sans qu'on l'ait vu tomber — tué ailleurs, ou à l'arrivée d'une partie : il
            // est déjà au sol.
            (true, true, Presence::Absent) => Presence::Fallen(f32::INFINITY),
            (true, true, Presence::Here) => Presence::Fallen(0.0),
            (true, false, _) => Presence::Here,
        };
        let changed = next != person.presence;
        if changed && next != Presence::Here {
            person.speed = 0.0;
        }
        person.presence = next;
        changed
    }

    /// Fait vaquer à leurs occupations les habitants assez proches, et dit combien marchent.
    ///
    /// `hour` est l'heure de jeu, qui décide de qui est de service ; `pace` l'allure de marche,
    /// lue sur l'animation elle-même pour que les pieds ne patinent pas.
    pub fn stir(&mut self, nav: &Navigation, eye: [f32; 3], hour: f32, pace: f32, dt: f32) -> usize {
        // Une nouvelle heure sonne : chacun reprend l'occupation qui lui revient.
        if self.hour.is_nan() || self.hour.floor() != hour.floor() {
            self.hour = hour;
            for person in self.people.iter_mut() {
                person.reconsider(hour);
            }
        }

        let mut walking = 0;
        for person in self.people.iter_mut() {
            let squared: f32 = (0..3).map(|a| (person.position[a] - eye[a]).powi(2)).sum();
            if squared > LIVE_RADIUS * LIVE_RADIUS || person.presence != Presence::Here {
                person.speed = 0.0;
                continue;
            }
            person.walk(nav, pace, dt);
            walking += person.is_walking() as usize;
        }
        walking
    }

    /// Redistribue la scène autour de `eye`, et dit si elle a changé.
    ///
    /// Un `true` oblige l'appelant à réinstaller la géométrie des emplacements ; un `false` lui
    /// permet de se contenter de redéformer les peaux déjà en place, ce qui est le cas de
    /// l'immense majorité des images.
    pub fn restage(&mut self, eye: [f32; 3]) -> bool {
        self.ranked.clear();
        for (number, person) in self.people.iter().enumerate() {
            if person.presence == Presence::Absent {
                continue;
            }
            let squared: f32 =
                (0..3).map(|a| (person.position[a] - eye[a]).powi(2)).sum();
            // Déjà en scène : on le garde un peu au-delà du rayon d'entrée.
            let limit = match self.on_stage.binary_search(&number).is_ok() {
                true => STAGE_RADIUS * STAGE_HYSTERESIS,
                false => STAGE_RADIUS,
            };
            if squared <= limit * limit {
                self.ranked.push((squared, number));
            }
        }

        // Les plus proches d'abord ; à égalité, le rang décide, pour que la scène ne dépende que
        // de la position du joueur.
        self.ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        self.ranked.truncate(STAGE_SIZE);

        let mut chosen: Vec<usize> = self.ranked.iter().map(|&(_, number)| number).collect();
        chosen.sort_unstable();
        let changed = chosen != self.on_stage;
        self.on_stage = chosen;
        changed
    }

    /// Où en est la lecture de la séquence pour cet habitant, dans les bornes de l'animation.
    pub fn read_head(&self, person: usize, start: f32, duration: f32) -> f32 {
        if duration <= 0.0 {
            return start;
        }
        let phase = self.people.get(person).map_or(0.0, |p| p.phase);
        start + (self.clock + phase * duration).rem_euclid(duration)
    }
}

/// Brasse un entier de façon que chaque bit d'entrée touche chaque bit de sortie.
///
/// Sert à enchaîner les tirages d'un même habitant : la graine du prochain but est le brassage de
/// celle du précédent, donc la promenade est la même à chaque exécution.
fn shuffle(seed: u32) -> u32 {
    let mut mixed = seed;
    mixed ^= mixed >> 16;
    mixed = mixed.wrapping_mul(0x7feb_352d);
    mixed ^= mixed >> 15;
    mixed = mixed.wrapping_mul(0x846c_a68b);
    mixed ^ (mixed >> 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crowd_along_x(count: usize, spacing: f32) -> Crowd {
        let people = (0..count)
            .map(|n| Person::new([n as f32 * spacing, 0.0, 0.0], 0.0, 1.0, 0, n as u32))
            .collect();
        Crowd::new(people)
    }

    #[test]
    fn la_scene_ne_retient_que_les_plus_proches() {
        let mut crowd = crowd_along_x(40, STAGE_RADIUS / 4.0);
        assert!(crowd.restage([0.0; 3]), "la première distribution est un changement");

        assert_eq!(crowd.on_stage().len(), STAGE_SIZE.min(5), "le rayon passe avant le compte");
        assert_eq!(crowd.on_stage()[0], 0, "et le plus proche en fait partie");
    }

    /// Une foule plus dense que la scène : c'est le compte qui tranche, et toujours en faveur des
    /// plus proches.
    #[test]
    fn une_foule_serree_garde_les_plus_proches() {
        let mut crowd = crowd_along_x(40, 10.0);
        crowd.restage([0.0; 3]);

        assert_eq!(crowd.on_stage(), &(0..STAGE_SIZE).collect::<Vec<_>>()[..]);
    }

    /// Un habitant pile à la frontière ne doit pas entrer et sortir à chaque image : chaque
    /// bascule coûte un téléversement complet de sa géométrie.
    #[test]
    fn la_frontiere_ne_clignote_pas() {
        let mut crowd = Crowd::new(vec![Person::new([STAGE_RADIUS * 0.99, 0.0, 0.0], 0.0, 1.0, 0, 1)]);
        assert!(crowd.restage([0.0; 3]));
        assert_eq!(crowd.on_stage(), &[0]);

        // Le joueur recule d'un cheveu : sans hystérésis, l'habitant sortirait aussitôt.
        assert!(!crowd.restage([-20.0, 0.0, 0.0]), "il reste en scène, et rien n'est à refaire");
        assert_eq!(crowd.on_stage(), &[0]);

        // Un vrai éloignement, lui, le fait bien sortir.
        assert!(crowd.restage([-STAGE_RADIUS, 0.0, 0.0]));
        assert!(crowd.on_stage().is_empty());
    }

    #[test]
    fn deux_voisins_ne_respirent_pas_ensemble() {
        let crowd = crowd_along_x(8, 100.0);
        let heads: Vec<f32> = (0..8).map(|n| crowd.read_head(n, 0.0, 2.0)).collect();

        for (number, &head) in heads.iter().enumerate() {
            assert!((0.0..2.0).contains(&head), "{number} lit hors de la séquence : {head}");
            for (other, &twin) in heads.iter().enumerate().skip(number + 1) {
                assert!(
                    (head - twin).abs() > 1e-4,
                    "{number} et {other} lisent au même instant : {head}"
                );
            }
        }
    }

    /// L'horloge avance pour tout le monde à la fois, sans que les décalages se rattrapent.
    #[test]
    fn l_horloge_avance_sans_rattraper_les_decalages() {
        let mut crowd = crowd_along_x(2, 100.0);
        let before = (crowd.read_head(0, 0.0, 10.0), crowd.read_head(1, 0.0, 10.0));
        crowd.advance(1.0);
        let after = (crowd.read_head(0, 0.0, 10.0), crowd.read_head(1, 0.0, 10.0));

        assert!((after.0 - before.0 - 1.0).abs() < 1e-4);
        assert!(((after.0 - after.1) - (before.0 - before.1)).abs() < 1e-4);
    }
}
