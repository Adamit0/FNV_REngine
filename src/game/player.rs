//! Le personnage à la première personne : où sont ses pieds, ce qui l'y retient, et à quelle
//! vitesse il se déplace.
//!
//! Les vitesses ne sont pas inventées : elles viennent des `GMST` du plugin, comme dans le jeu
//! d'origine. La gravité, elle, n'y figure pas — c'est un réglage du monde Havok, et elle se
//! déduit de l'échelle du moteur (voir `UNITS_PER_METRE`).

use crate::formats::esm::EsmContents;
use crate::game::collision::CollisionWorld;

/// Combien d'unités du jeu font un mètre.
///
/// C'est l'échelle du monde Havok de Gamebryo : les corps rigides des `.nif` sont exprimés dans
/// une unité qui vaut très exactement 69,99 unités de jeu, et c'est elle qui relie les constantes
/// physiques réelles aux distances du plugin. Un humain d'1,80 m mesure donc environ 126 unités —
/// ce qui recoupe bien la taille des portes et des étages du décor.
pub const UNITS_PER_METRE: f32 = 69.99;

/// Hauteur des yeux au-dessus des pieds : 1,70 m à l'échelle du moteur.
const EYE_HEIGHT: f32 = 1.70 * UNITS_PER_METRE;

/// Hauteur du saut, en unités du jeu. Fallout 3 la publiait dans un `GMST` (`fJumpHeightMin`) que
/// New Vegas n'a pas conservé ; on garde sa valeur, qui donne le même saut mou et haut.
const JUMP_HEIGHT: f32 = 76.0;

/// Multiplicateur de course rapide. Celui-ci n'a aucun équivalent dans le jeu : c'est un confort
/// de moteur, pour traverser 500 000 unités de désert sans y passer la soirée.
const SPRINT_MULT: f32 = 3.0;

/// Rayon du corps : la demi-largeur d'épaules d'un adulte, 25 cm à l'échelle du moteur.
///
/// C'est le seul chiffre du personnage qui n'ait pas d'équivalent dans les données du jeu — la
/// capsule du joueur vit dans l'exécutable d'origine, pas dans le plugin. Le décor confirme qu'il
/// laisse le passage : le battant de `wastelandhomeextdoorint.nif` mesure 96 unités de large, sa
/// coque Havok 92, contre 35 pour le diamètre du personnage.
pub const BODY_RADIUS: f32 = 0.25 * UNITS_PER_METRE;

/// Hauteur du corps, du sol au sommet du crâne : les yeux sont dix centimètres plus bas.
pub const BODY_HEIGHT: f32 = EYE_HEIGHT + 0.10 * UNITS_PER_METRE;

/// Comment le point de vue se déplace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Marche au sol, soumise à la gravité.
    FirstPerson,
    /// Vol libre, sans gravité ni sol : le mode « god » de la touche `²`.
    God,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::FirstPerson => "première personne",
            Mode::God => "god mode (vol libre)",
        }
    }
}

/// Les constantes de déplacement, telles que le jeu les déclare.
#[derive(Debug, Clone, Copy)]
pub struct Movement {
    /// Vitesse de marche, en unités par seconde (`fMoveBaseSpeed`).
    pub walk: f32,
    /// Vitesse de course (`fMoveBaseSpeed * fMoveRunMult`), le régime normal du joueur.
    pub run: f32,
    /// Accélération de la pesanteur, en unités par seconde carrée.
    pub gravity: f32,
    /// Vitesse verticale initiale d'un saut, calculée pour atteindre `JUMP_HEIGHT`.
    pub jump_speed: f32,
    pub eye_height: f32,
    /// Vitesse verticale du saut qui sort de l'eau : `fJumpSwimmingMult` fois la hauteur du saut.
    pub leap: f32,
}

impl Default for Movement {
    fn default() -> Self {
        Self::from_settings(&EsmContents::default())
    }
}

impl Movement {
    /// Lit les constantes dans les réglages du plugin, avec les valeurs de New Vegas en repli.
    pub fn from_settings(esm: &EsmContents) -> Self {
        let walk = esm.setting("fMoveBaseSpeed", 77.0).max(1.0);
        let gravity = 9.81 * UNITS_PER_METRE;
        Self {
            walk,
            run: walk * esm.setting("fMoveRunMult", 4.0).max(1.0),
            gravity,
            // Vitesse nécessaire pour culminer à `JUMP_HEIGHT` : v = racine(2 g h).
            jump_speed: (2.0 * gravity * JUMP_HEIGHT).sqrt(),
            eye_height: EYE_HEIGHT,
            leap: (2.0 * gravity * JUMP_HEIGHT * esm.setting("fJumpSwimmingMult", 2.0).clamp(0.5, 4.0)).sqrt(),
        }
    }
}

/// Ce que les touches demandent pour ce pas de simulation.
#[derive(Debug, Default, Clone, Copy)]
pub struct Input {
    /// Avancer (+1) ou reculer (-1), déjà normalisé avec `right` par l'appelant.
    pub forward: f32,
    /// Aller à droite (+1) ou à gauche (-1).
    pub right: f32,
    pub jump: bool,
    /// Course rapide (Maj).
    pub sprint: bool,
    /// Marche (Verr. Maj) : la vitesse lente du jeu, au lieu de la course par défaut.
    pub walk: bool,
    /// Dans l'eau : monter (+1) ou descendre (-1).
    pub rise: f32,
    /// L'inclinaison du regard, en radians : sous l'eau, on nage où l'on regarde.
    pub pitch: f32,
    /// L'altitude de l'eau à la verticale du personnage, s'il y en a.
    pub water: Option<f32>,
}

/// La nage. Le plugin n'a gardé aucun de ses réglages, hors la hauteur du saut : ces allures sont les
/// nôtres, en part de la course.
const SWIM_PACE: f32 = 0.5;
const SWIM_SLOW: f32 = 0.3;
const SWIM_HASTE: f32 = 1.6;
/// À quelle vitesse l'élan rejoint ce que demandent les touches, par seconde.
const SWIM_GRIP: f32 = 4.0;
/// Ce qui remonte un nageur immobile, en unités par seconde.
const BUOYANCY: f32 = 45.0;
/// L'œil d'un nageur en surface, au-dessus de l'eau.
const AFLOAT: f32 = 14.0;
/// L'eau à cette part de la hauteur des yeux fait perdre pied ; un peu moins haut, on le reprend.
const LOSES_FOOTING: f32 = 0.82;
const FINDS_FOOTING: f32 = 0.74;

/// Ce qui porte le personnage sous les pieds.
///
/// La distinction qui compte est entre les deux derniers. Dehors, sortir des cellules chargées
/// veut dire qu'on ne sait rien du sol : tomber serait tomber sans fin, donc on garde l'altitude.
/// Dans une pièce close, il n'y a pas davantage de relief — mais le plancher est là, sous la forme
/// d'un maillage comme un autre. Confondre les deux cas laissait le joueur flotter dans le saloon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ground {
    /// Le relief est connu ici, à cette altitude.
    Terrain(f32),
    /// Pas de relief, mais du décor solide : la gravité s'applique, la collision rattrape.
    Solid,
    /// Rien de chargé : le personnage conserve son altitude.
    Void,
}

/// Le personnage : sa position au sol et son état vertical.
pub struct Player {
    /// Position des pieds, en unités du jeu.
    pub feet: [f32; 3],
    /// Vitesse verticale, positive vers le haut.
    pub vertical_speed: f32,
    /// `true` quand les pieds touchent le sol — ce qui autorise le saut.
    pub on_ground: bool,
    pub mode: Mode,
    /// Il nage : l'eau le porte, et il va où il regarde.
    pub swimming: bool,
    drift: [f32; 3],
    /// Ce qui le projette, à l'horizontale.
    push: [f32; 2],
}

/// Ce que le sol retient par seconde de qui est projeté : il s'arrête en une demi-seconde.
const SCRAPE: f32 = 6.0;

impl Player {
    pub fn new(feet: [f32; 3], mode: Mode) -> Self {
        Self { feet, vertical_speed: 0.0, on_ground: false, mode, swimming: false, drift: [0.0; 3], push: [0.0; 2] }
    }

    /// Position de la caméra : les yeux, au-dessus des pieds.
    pub fn eye(&self, movement: &Movement) -> [f32; 3] {
        [self.feet[0], self.feet[1], self.feet[2] + movement.eye_height]
    }

    /// Hauteur de l'œil assis, dès l'activation ou la reprise d'une partie.
    pub fn seated_eye(&self, movement: &Movement) -> [f32; 3] {
        [self.feet[0], self.feet[1], self.feet[2] + movement.eye_height * 0.62]
    }

    /// Passe en marche ou en vol libre.
    ///
    /// `eye` est la position actuelle de la caméra : en repassant en marche, le personnage
    /// reprend pied juste dessous, puis retombe si le sol est plus bas. Sans ça, quitter le vol
    /// libre à mi-hauteur téléporterait le point de vue là où il était avant de décoller.
    ///
    /// Renvoie `false` si le mode demandé était déjà le sien — la console s'en sert pour ne pas
    /// annoncer un changement qui n'a pas eu lieu.
    pub fn set_mode(&mut self, mode: Mode, eye: [f32; 3], movement: &Movement) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        self.swimming = false;
        self.feet = [eye[0], eye[1], eye[2] - movement.eye_height];
        self.vertical_speed = 0.0;
        self.on_ground = false;
        true
    }

    /// Dégage le personnage du décor solide et le pose dessus s'il y a lieu.
    ///
    /// Le relief ne suffit pas à choisir une altitude d'apparition : un plancher, une véranda ou
    /// une passerelle passent au-dessus du terrain qu'ils recouvrent, et y apparaître reviendrait
    /// à commencer la partie coincé entre les lattes. Renvoie de combien il a fallu le remonter.
    pub fn settle(&mut self, solid: &CollisionWorld) -> f32 {
        let contact = solid.resolve(self.feet, BODY_RADIUS, BODY_HEIGHT);
        let lift = contact.position[2] - self.feet[2];
        self.feet = contact.position;
        self.on_ground |= contact.grounded;
        lift
    }

    /// Le projette à cette vitesse, en unités par seconde.
    pub fn throw(&mut self, velocity: [f32; 3]) {
        self.push = [velocity[0], velocity[1]];
        self.vertical_speed = self.vertical_speed.max(velocity[2]);
        self.on_ground = false;
    }

    /// Le vol de qui est projeté, par petits pas : à 700 unités par seconde, une image de trop le ferait passer
    /// de l'autre côté d'un mur. Ce que le mur lui prend est perdu.
    fn fly(&mut self, solid: &CollisionWorld, dt: f32, walked: bool) {
        let far = self.push[0].hypot(self.push[1]) * dt;
        if far < 1e-3 {
            return;
        }
        // La première poussée et le dernier pas de course pourraient ensemble
        // traverser un mur, même si chacun est plus court que le rayon.
        if walked {
            self.feet = solid.resolve(self.feet, BODY_RADIUS, BODY_HEIGHT).position;
        }
        let steps = (far / (BODY_RADIUS * 0.5)).ceil();
        let from = self.feet;
        for _ in 0..steps as u32 {
            for axis in 0..2 {
                self.feet[axis] += self.push[axis] * dt / steps;
            }
            let held = solid.resolve(self.feet, BODY_RADIUS, BODY_HEIGHT);
            (self.feet[0], self.feet[1]) = (held.position[0], held.position[1]);
        }
        let grip = if self.on_ground { (1.0 - SCRAPE * dt).max(0.0) } else { 1.0 };
        for axis in 0..2 {
            let gone = (self.feet[axis] - from[axis]) / dt;
            // Un mur arrête, il ne renvoie pas.
            self.push[axis] = if gone * self.push[axis] <= 0.0 { 0.0 } else { gone * grip };
        }
    }

    /// Avance la simulation d'un pas et renvoie la nouvelle position des yeux.
    ///
    /// `solid` est le décor qui l'arrête — murs, rochers, meubles. Il passe **après** le relief :
    /// le terrain dit où est le sol, le décor a ensuite le dernier mot sur la position, car un
    /// plancher de bâtiment se trouve presque toujours au-dessus du terrain qu'il recouvre.
    pub fn step(
        &mut self,
        ground: Ground,
        solid: &CollisionWorld,
        yaw: f32,
        input: Input,
        movement: &Movement,
        dt: f32,
    ) -> [f32; 3] {
        let depth = input.water.filter(|_| ground != Ground::Void).map_or(0.0, |level| level - self.feet[2]);
        if !self.swimming && depth > movement.eye_height * LOSES_FOOTING && self.vertical_speed <= 0.0 {
            self.swimming = true;
            // Le plongeon s'amortit dans l'eau.
            self.drift = [0.0, 0.0, self.vertical_speed * 0.4];
        }
        if let (true, Some(level)) = (self.swimming && depth > 0.0, input.water) {
            return self.stroke(level, ground, solid, yaw, input, movement, dt);
        }
        self.swimming = false;

        // L'eau freine dès le genou.
        let wading = 1.0 - 0.4 * ((depth - 30.0) / 60.0).clamp(0.0, 1.0);
        let speed = if input.walk { movement.walk } else { movement.run }
            * if input.sprint { SPRINT_MULT } else { 1.0 }
            * wading;

        // Le déplacement suit le lacet seul : lever les yeux vers le ciel ne doit pas faire
        // décoller, contrairement à la caméra libre qui avance dans l'axe du regard.
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let dx = (cos_yaw * input.forward + sin_yaw * input.right) * speed * dt;
        let dy = (sin_yaw * input.forward - cos_yaw * input.right) * speed * dt;
        // À 30 images/s le sprint avance de 31 unités, plus que le rayon du corps.
        // Si l'axe de la capsule passe le mur, le dégagement pousse du mauvais côté.
        // Le dernier pas reste celui de la gravité et du contact final, plus bas.
        // Une unité de marge pour l'arrondi des coordonnées loin de l'origine.
        const STRIDE: f32 = BODY_RADIUS - 1.0;
        let distance2 = dx * dx + dy * dy;
        if distance2 >= STRIDE * STRIDE && solid.body_count() != 0 {
            // Borner le travail si un plugin donne une vitesse démesurée.
            // Le sprint ordinaire prend au plus six pas en 100 ms.
            let extra = (distance2.sqrt() / STRIDE).min(63.0) as u32;
            let stride = [dx, dy].map(|d| d / (extra + 1) as f32);
            for i in 1..=extra {
                let [x, y, z] = self.feet;
                let at = [x + stride[0] * i as f32, y + stride[1] * i as f32, z];
                let held = solid.resolve(at, BODY_RADIUS, BODY_HEIGHT);
                // Ne cumuler que les corrections. En terrain libre, le pas
                // entier reste exact, même très loin de l'origine du monde.
                for axis in 0..3 {
                    self.feet[axis] += held.position[axis] - at[axis];
                }
            }
        }
        self.feet[0] += dx;
        self.feet[1] += dy;
        self.fly(solid, dt, distance2 > 0.0);

        match ground {
            Ground::Void => {
                self.vertical_speed = 0.0;
                self.on_ground = false;
            }
            Ground::Terrain(_) | Ground::Solid => {
                if input.jump && self.on_ground {
                    self.vertical_speed = movement.jump_speed;
                    self.on_ground = false;
                }
                self.vertical_speed -= movement.gravity * dt;
                self.feet[2] += self.vertical_speed * dt;

                // Le plancher du relief, quand il y en a un. Dans une pièce close il n'y en a
                // aucun : c'est `solid` qui rattrape la chute, un pas plus bas.
                if let Ground::Terrain(altitude) = ground {
                    if self.feet[2] <= altitude {
                        self.feet[2] = altitude;
                        self.vertical_speed = 0.0;
                        self.on_ground = true;
                    }
                }
            }
        }

        let contact = solid.resolve(self.feet, BODY_RADIUS, BODY_HEIGHT);
        self.feet = contact.position;
        // Se poser sur une caisse, c'est être au sol : on peut y sauter, et surtout la chute
        // doit s'arrêter là. Sans cette remise à zéro, la vitesse continuerait de croître sous
        // le plancher jusqu'à dépasser le rayon de la capsule en une image — et à le traverser.
        if contact.grounded {
            self.on_ground = true;
            self.vertical_speed = self.vertical_speed.max(0.0);
        }

        self.eye(movement)
    }

    /// Un pas de nage, sous une eau à l'altitude `level`.
    #[allow(clippy::too_many_arguments)]
    fn stroke(
        &mut self, level: f32, ground: Ground, solid: &CollisionWorld, yaw: f32, input: Input, movement: &Movement, dt: f32,
    ) -> [f32; 3] {
        let highest = level - (movement.eye_height - AFLOAT);
        let surfaced = self.feet[2] > highest - 4.0;
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let (mut sin_pitch, mut cos_pitch) = input.pitch.sin_cos();
        // En surface, on y reste tant qu'on ne regarde pas franchement vers le bas.
        if surfaced && sin_pitch > -0.35 {
            (sin_pitch, cos_pitch) = (0.0, 1.0);
        }
        let ahead = cos_pitch * input.forward;
        let mut way = [
            cos_yaw * ahead + sin_yaw * input.right,
            sin_yaw * ahead - cos_yaw * input.right,
            sin_pitch * input.forward + input.rise,
        ];
        let length = way.iter().map(|v| v * v).sum::<f32>().sqrt();
        let pace = movement.run
            * if input.walk { SWIM_SLOW } else { SWIM_PACE }
            * if input.sprint { SWIM_HASTE } else { 1.0 };
        way = way.map(|v| v / length.max(1.0) * pace);
        if length < 0.01 {
            way[2] = BUOYANCY;
        }
        if surfaced && way[2] >= 0.0 {
            way[2] = (highest - self.feet[2]) * 4.0;
        }
        let grip = (SWIM_GRIP * dt).min(1.0);
        let before = self.feet;
        for axis in 0..3 {
            self.drift[axis] += (way[axis] - self.drift[axis]) * grip;
            self.feet[axis] += self.drift[axis] * dt;
        }
        self.feet[2] = self.feet[2].min(highest.max(before[2]));

        let mut footing = false;
        if let Ground::Terrain(altitude) = ground
            && self.feet[2] <= altitude
        {
            self.feet[2] = altitude;
            footing = true;
        }
        // Une chute garde une partie de sa vitesse sous l'eau. Comme à pied,
        // intercaler des contacts avant de passer de l'autre côté d'une dalle.
        let goal = self.feet;
        let mut delta = [0, 1, 2].map(|k| goal[k] - before[k]);
        // Le rattrapage d'un sol plus haut ne traverse pas le décor enfoui.
        if footing && delta[2] > 0. {
            delta[2] = 0.;
        }
        const STRIDE: f32 = BODY_RADIUS - 1.;
        let distance2 = delta.iter().map(|d| d * d).sum::<f32>();
        if distance2 >= STRIDE * STRIDE && solid.body_count() != 0 {
            let steps = 1 + (distance2.sqrt() / STRIDE).min(63.) as u32;
            for left in (1..steps).rev() {
                // Seule la correction déplace la destination, sans cumuler les arrondis.
                let t = left as f32 / steps as f32;
                let at = [0, 1, 2].map(|k| self.feet[k] - delta[k] * t);
                let held = solid.resolve(at, BODY_RADIUS, BODY_HEIGHT);
                for k in 0..3 {
                    self.feet[k] += held.position[k] - at[k];
                }
            }
        }
        let contact = solid.resolve(self.feet, BODY_RADIUS, BODY_HEIGHT);
        let pushed = (contact.position[0] - goal[0]).hypot(contact.position[1] - goal[1]);
        self.feet = contact.position;
        footing |= contact.grounded;
        if footing {
            self.drift[2] = self.drift[2].max(0.0);
        }
        (self.vertical_speed, self.on_ground) = (0.0, false);
        // Contre un ponton ou une berge raide, Espace hisse hors de l'eau.
        if surfaced && input.rise > 0.0 && (pushed > 0.2 || footing) {
            (self.swimming, self.vertical_speed) = (false, movement.leap);
        } else if footing && level - self.feet[2] < movement.eye_height * FINDS_FOOTING {
            (self.swimming, self.on_ground) = (false, true);
        }
        self.eye(movement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    /// Un décor posé droit, sans rotation.
    const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    /// Un marcheur, ses constantes, et un monde sans rien de solide : la plupart de ces essais
    /// ne portent que sur la gravité et le clavier.
    fn walker(z: f32) -> (Player, Movement, CollisionWorld) {
        (
            Player::new([0.0, 0.0, z], Mode::FirstPerson),
            Movement::default(),
            CollisionWorld::default(),
        )
    }

    /// Le personnage lâché en l'air doit se poser sur le sol, et y rester.
    #[test]
    fn falls_onto_the_ground_and_stays_there() {
        let (mut player, movement, solid) = walker(500.0);
        for _ in 0..120 {
            player.step(Ground::Terrain(100.0), &solid, 0.0, Input::default(), &movement, DT);
        }
        assert!(player.on_ground, "le personnage doit avoir atterri");
        assert!((player.feet[2] - 100.0).abs() < 1e-3, "altitude {}", player.feet[2]);
        assert_eq!(player.vertical_speed, 0.0);
    }

    /// Un saut doit culminer à peu près à la hauteur annoncée. La marge tient au pas de temps
    /// discret : le sommet tombe rarement pile sur une image.
    /// Projeté, on s'arrête : ni glissade sans fin, ni arrêt net.
    #[test]
    fn a_thrown_player_flies_then_stops() {
        let (mut player, movement, solid) = walker(0.0);
        player.throw([400.0, 0.0, 140.0]);
        let mut go = |frames: u32| {
            for _ in 0..frames {
                player.step(Ground::Terrain(0.0), &solid, 0.0, Input::default(), &movement, DT);
            }
            player.feet[0]
        };
        let landed = go(120);
        assert!((60.0..500.0).contains(&landed), "{landed}");
        assert!(go(60) - landed < 1.0);
    }

    #[test]
    fn a_jump_reaches_about_its_nominal_height() {
        let (mut player, movement, solid) = walker(0.0);
        player.step(Ground::Terrain(0.0), &solid, 0.0, Input::default(), &movement, DT);
        assert!(player.on_ground);

        let jump = Input { jump: true, ..Input::default() };
        let mut apex: f32 = 0.0;
        player.step(Ground::Terrain(0.0), &solid, 0.0, jump, &movement, DT);
        for _ in 0..200 {
            player.step(Ground::Terrain(0.0), &solid, 0.0, Input::default(), &movement, DT);
            apex = apex.max(player.feet[2]);
        }
        assert!((apex - JUMP_HEIGHT).abs() < 5.0, "sommet du saut à {apex}");
        assert!(player.on_ground, "le saut doit retomber");
    }

    /// Dans une pièce close il n'y a pas de relief, et le personnage doit quand même tomber : son
    /// plancher est un maillage, et c'est la collision qui l'arrête. Confondre ce cas avec « rien
    /// n'est chargé » le laissait flotter à mi-hauteur du Prospector Saloon.
    #[test]
    fn without_terrain_but_over_solid_ground_one_still_falls() {
        let (mut player, movement, solid) = walker(500.0);
        for _ in 0..30 {
            player.step(Ground::Solid, &solid, 0.0, Input::default(), &movement, DT);
        }
        assert!(player.feet[2] < 500.0, "altitude {} : la gravité doit s'appliquer", player.feet[2]);
        assert!(player.vertical_speed < 0.0, "il doit être en train de tomber");
    }

    /// Hors des cellules chargées, en revanche, on ne sait rien du sol : tomber serait tomber sans
    /// fin. Le personnage garde alors son altitude.
    #[test]
    fn with_nothing_loaded_one_keeps_ones_altitude() {
        let (mut player, movement, solid) = walker(500.0);
        for _ in 0..30 {
            player.step(Ground::Void, &solid, 0.0, Input::default(), &movement, DT);
        }
        assert_eq!(player.feet[2], 500.0);
        assert_eq!(player.vertical_speed, 0.0);
    }

    /// Sauter n'est possible qu'appuyé sur le sol : sinon on monte indéfiniment en gardant la
    /// touche enfoncée.
    #[test]
    fn cannot_jump_while_airborne() {
        let (mut player, movement, solid) = walker(1000.0);
        let jump = Input { jump: true, ..Input::default() };
        for _ in 0..30 {
            player.step(Ground::Terrain(0.0), &solid, 0.0, jump, &movement, DT);
        }
        assert!(player.feet[2] < 1000.0, "altitude {}", player.feet[2]);
    }

    /// Le déplacement suit le lacet et ignore le regard vertical.
    #[test]
    fn walks_along_the_yaw() {
        let (mut player, movement, solid) = walker(0.0);
        let forward = Input { forward: 1.0, ..Input::default() };
        player.step(Ground::Terrain(0.0), &solid, std::f32::consts::FRAC_PI_2, forward, &movement, DT);
        assert!(player.feet[0].abs() < 1e-3, "lacet 90 degrés : on avance vers +Y");
        assert!(player.feet[1] > 0.0);
    }

    /// La course est le régime par défaut, la marche demande une touche.
    #[test]
    fn running_is_the_default_pace() {
        let movement = Movement::default();
        assert!(movement.run > movement.walk);

        let (mut running, _, solid) = walker(0.0);
        let mut walking = Player::new([0.0; 3], Mode::FirstPerson);
        let forward = Input { forward: 1.0, ..Input::default() };
        running.step(Ground::Terrain(0.0), &solid, 0.0, forward, &movement, DT);
        walking.step(Ground::Terrain(0.0), &solid, 0.0, Input { walk: true, ..forward }, &movement, DT);
        assert!(running.feet[0] > walking.feet[0]);
    }

    /// Hors des cellules chargées, il n'y a pas de sol : le personnage flotte plutôt que de
    /// tomber sans fin.
    #[test]
    fn without_ground_the_altitude_is_kept() {
        let (mut player, movement, solid) = walker(4200.0);
        for _ in 0..120 {
            player.step(Ground::Void, &solid, 0.0, Input::default(), &movement, DT);
        }
        assert_eq!(player.feet[2], 4200.0);
    }

    /// Un mur en travers du chemin doit arrêter la marche, et non se laisser traverser.
    #[test]
    fn a_wall_stops_the_walk() {
        let (mut player, movement, mut solid) = walker(0.0);
        // Un panneau vertical à trois cents unités devant, large et haut de reste.
        let vertices = [
            [300.0, -400.0, 0.0],
            [300.0, 400.0, 0.0],
            [300.0, 400.0, 400.0],
            [300.0, -400.0, 400.0],
        ];
        let shape = solid.add_shape(&vertices, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        solid.place(shape, [0.0; 3], IDENTITY, 1.0);

        let forward = Input { forward: 1.0, ..Input::default() };
        // Deux secondes de course : de quoi parcourir mille unités s'il n'y avait rien.
        for _ in 0..120 {
            player.step(Ground::Terrain(0.0), &solid, 0.0, forward, &movement, DT);
        }
        assert!(
            player.feet[0] < 300.0 - BODY_RADIUS + 1.0,
            "le mur doit arrêter la marche, pieds à x = {}",
            player.feet[0]
        );
        assert!(player.feet[0] > 200.0, "et l'arrêt doit se faire contre lui, pas avant");
    }

    fn door_at(solid: &mut CollisionWorld, x: f32) {
        let door = [[0., -256., 0.], [0., 256., 0.], [0., 0., 256.]];
        let shape = solid.add_shape(&door, &[[0, 1, 2]]).unwrap();
        solid.place(shape, [x, 0., 0.], IDENTITY, 1.);
    }

    #[test]
    fn a_long_stride_slides_up_the_ramp_without_crossing_the_door() {
        let movement = Movement::default();
        let mut solid = CollisionWorld::default();
        // Porte à x = 64 et rampe à z = 64 + y/4. Le joueur glisse le long de la porte.
        door_at(&mut solid, 64.);
        let ramp = [[-512., -256., 0.], [512., -256., 0.], [0., 512., 192.]];
        let shape = solid.add_shape(&ramp, &[[0, 1, 2]]).unwrap();
        solid.place(shape, [0.; 3], IDENTITY, 1.);
        for sign in [1., -1.] {
            for (dt, sprint, shove) in [
                (1. / 30., true, false), (0.1, false, false), (0.1, true, false),
                (DT, true, false), (DT, true, true),
            ] {
                let start = 64. - sign * BODY_RADIUS;
                let mut player = Player::new([start, 0., 64.], Mode::FirstPerson);
                player.settle(&solid);
                if shove {
                    player.throw([sign * 360., 0., 0.]);
                }
                let input = Input { forward: sign * 0.8, right: -0.6, sprint, ..Input::default() };
                player.step(Ground::Solid, &solid, 0., input, &movement, dt);
                let [x, y, z] = player.feet;
                assert!((x - start).abs() < 0.01, "porte franchie de {start} à {x} en {dt} s");
                let speed = movement.run * if sprint { SPRINT_MULT } else { 1. };
                assert!((y - 0.6 * speed * dt).abs() < 0.01, "glissement perdu : {y}");
                assert!(player.on_ground && player.vertical_speed == 0.);
                assert!((64.0..65.0).contains(&(z - 0.25 * y)), "pieds hors de la pente : {z}");
            }
        }
    }

    #[test]
    fn a_shorter_stride_can_round_to_the_door_plane() {
        let (mut player, movement, mut solid) = walker(0.);
        door_at(&mut solid, 250_000.);
        let start = 250_000. - BODY_RADIUS;
        player.feet[0] = start;
        let dt = 0.018935;
        let distance = movement.run * SPRINT_MULT * dt;
        assert!(distance < BODY_RADIUS && start + distance == 250_000.);
        let input = Input { forward: 1., sprint: true, ..Input::default() };
        player.step(Ground::Terrain(0.), &solid, 0., input, &movement, dt);
        assert_eq!(player.feet[0], start);
    }

    #[test]
    fn distant_scenery_does_not_change_the_end_of_a_sprint() {
        let (mut player, movement, mut solid) = walker(0.);
        player.feet[0] = 250_000.;
        door_at(&mut solid, 0.);
        let input = Input { forward: 1., sprint: true, ..Input::default() };
        player.step(Ground::Terrain(0.), &solid, 0., input, &movement, 0.1);
        assert_eq!(player.feet[0], 250_000. + movement.run * SPRINT_MULT * 0.1);
    }

    /// Un plancher au-dessus du terrain porte le personnage : la chute s'y arrête, et il peut y
    /// sauter. Sans quoi on tomberait au travers de tous les étages du jeu.
    #[test]
    fn a_floor_above_the_terrain_carries_the_walker() {
        let (mut player, movement, mut solid) = walker(400.0);
        let vertices = [
            [-300.0, -300.0, 200.0],
            [300.0, -300.0, 200.0],
            [300.0, 300.0, 200.0],
            [-300.0, 300.0, 200.0],
        ];
        let shape = solid.add_shape(&vertices, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        solid.place(shape, [0.0; 3], IDENTITY, 1.0);

        for _ in 0..120 {
            player.step(Ground::Terrain(0.0), &solid, 0.0, Input::default(), &movement, DT);
        }
        assert!(player.on_ground, "le personnage doit reposer sur le plancher");
        assert!(
            (player.feet[2] - 200.0).abs() < 1.0,
            "et à sa hauteur, pas au sol du terrain : z = {}",
            player.feet[2]
        );
        assert_eq!(player.vertical_speed, 0.0, "la chute doit s'être arrêtée");
    }

    /// Fait nager dix secondes au plus au-dessus d'un fond à zéro, l'eau à `level`.
    fn swim(player: &mut Player, movement: &Movement, level: f32, seconds: f32, input: Input) {
        let input = Input { water: Some(level), ..input };
        for _ in 0..(seconds / DT) as usize {
            player.step(Ground::Terrain(0.0), &CollisionWorld::default(), 0.0, input, movement, DT);
        }
    }

    #[test]
    fn diving_onto_a_thin_floor_stops_above_either_side() {
        for face in [[0, 1, 2], [0, 2, 1]] {
            let (mut player, movement, mut solid) = walker(3.);
            let v = [[-128., -128., 0.], [0., 128., 0.], [128., -128., 0.]];
            let shape = solid.add_shape(&v, &[face]).unwrap();
            solid.place(shape, [0.; 3], IDENTITY, 1.);
            player.vertical_speed = -1200.;
            let input = Input { water: Some(128.), ..Input::default() };
            player.step(Ground::Solid, &solid, 0., input, &movement, 0.1);
            assert!(player.swimming && player.feet[2].abs() < 0.01);
            assert_eq!(player.drift[2], 0.);
        }
    }

    #[test]
    fn swimming_up_a_bank_ignores_a_buried_wall() {
        let (mut player, movement, mut solid) = walker(0.);
        let wall = [[20., -256., 23.75], [20., 256., 23.75], [20., 0., -256.]];
        let id = solid.add_shape(&wall, &[[0, 1, 2]]).unwrap();
        solid.place(id, [0.; 3], IDENTITY, 1.);
        player.swimming = true;
        let speed = movement.run * SWIM_PACE * SWIM_HASTE;
        player.drift[0] = speed;
        let input = Input { water: Some(300.), forward: 1., sprint: true, ..Input::default() };
        player.step(Ground::Terrain(24.), &solid, 0., input, &movement, 0.1);
        assert_eq!(player.feet, [speed * 0.1, 0., 24.]);
    }

    #[test]
    fn falling_into_deep_water_one_floats_with_the_eyes_out() {
        let (mut player, movement, _) = walker(900.0);
        swim(&mut player, &movement, 600.0, 12.0, Input::default());
        assert!(player.swimming && !player.on_ground);
        let eye = player.eye(&movement)[2];
        assert!((eye - 600.0 - AFLOAT).abs() < 2.0, "l'œil est à {eye}");
        let far = player.feet[0];
        swim(&mut player, &movement, 600.0, 2.0, Input { forward: 1.0, pitch: -0.2, ..Input::default() });
        assert!(player.feet[0] - far > 150.0 && (player.eye(&movement)[2] - eye).abs() < 2.0, "il nage en surface");
    }

    #[test]
    fn one_dives_where_one_looks_and_comes_back_up() {
        let (mut player, movement, _) = walker(500.0);
        swim(&mut player, &movement, 600.0, 3.0, Input::default());
        let top = player.feet[2];
        swim(&mut player, &movement, 600.0, 2.0, Input { forward: 1.0, pitch: -1.0, ..Input::default() });
        assert!(player.feet[2] < top - 120.0, "il plonge");
        swim(&mut player, &movement, 600.0, 10.0, Input { rise: -1.0, ..Input::default() });
        assert!(player.feet[2].abs() < 1.0 && player.swimming, "il touche le fond sans marcher");
        swim(&mut player, &movement, 600.0, 6.0, Input { rise: 1.0, ..Input::default() });
        assert!((player.feet[2] - top).abs() < 2.0, "il remonte sans sortir de l'eau : {}", player.feet[2]);
    }

    #[test]
    fn shallow_water_is_walked_and_slows() {
        let (mut player, movement, _) = walker(0.0);
        let run = Input { forward: 1.0, ..Input::default() };
        swim(&mut player, &movement, 60.0, 1.0, run);
        assert!(!player.swimming && player.on_ground);
        assert!(player.feet[0] < movement.run * 0.95 && player.feet[0] > movement.run * 0.6);
        // Le fond remonte sous un nageur : il reprend pied.
        player.feet[2] = 200.0;
        swim(&mut player, &movement, 300.0, 2.0, Input::default());
        assert!(player.swimming);
        swim(&mut player, &movement, 80.0, 2.0, Input::default());
        assert!(!player.swimming && player.on_ground);
    }

    #[test]
    fn space_hoists_the_swimmer_onto_a_pier() {
        let (mut player, movement, mut solid) = walker(200.0);
        let (deck, face) = (330.0, 60.0);
        let vertices = [
            [face, -300.0, 0.0], [face, 300.0, 0.0], [face, 300.0, deck], [face, -300.0, deck],
            [face + 2000.0, 300.0, deck], [face + 2000.0, -300.0, deck],
        ];
        let shape = solid.add_shape(&vertices, &[[0, 1, 2], [0, 2, 3], [3, 2, 4], [3, 4, 5]]).unwrap();
        solid.place(shape, [0.0; 3], IDENTITY, 1.0);
        let mut input = Input { water: Some(300.0), forward: 1.0, ..Input::default() };
        for frame in 0..360 {
            input.rise = if frame > 180 { 1.0 } else { 0.0 };
            player.step(Ground::Terrain(0.0), &solid, 0.0, input, &movement, DT);
            if frame == 180 {
                assert!(player.swimming && player.feet[0] < face, "le ponton l'arrête");
            }
        }
        assert!(player.on_ground && (player.feet[2] - deck).abs() < 2.0, "pieds à {:?}", player.feet);
    }

    /// Quitter le vol libre repose les pieds sous la caméra, pas là où on avait décollé.
    #[test]
    fn leaving_god_mode_lands_under_the_camera() {
        let movement = Movement::default();
        let mut player = Player::new([0.0, 0.0, 0.0], Mode::God);
        let eye = [10.0, 20.0, 3000.0];
        assert!(player.set_mode(Mode::FirstPerson, eye, &movement));
        assert_eq!(player.mode, Mode::FirstPerson);
        assert_eq!(player.feet[0], 10.0);
        assert!((player.eye(&movement)[2] - 3000.0).abs() < 1e-3);
        // Redemander le mode courant ne doit rien déplacer : la console s'en sert pour ne pas
        // annoncer un changement, et un « oui » ici téléporterait les pieds à chaque appel.
        assert!(!player.set_mode(Mode::FirstPerson, [0.0; 3], &movement));
        assert_eq!(player.feet[0], 10.0);
    }
}
