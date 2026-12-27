//! Simulation CPU des systèmes de particules.
//!
//! Un `NiParticleSystem` de Fallout ne contient aucune particule : son bloc de données est un
//! tampon vide, dimensionné pour la capacité voulue, que le moteur remplit à l'exécution à
//! partir des *modificateurs* attachés au système. Reproduire ça demande donc une vraie
//! simulation, pas un décodage de géométrie.
//!
//! Le modèle retenu couvre ce qui se voit : naissance dans un volume, vitesse initiale donnée
//! par un couple d'angles avec dispersion, accélération constante, mort par âge, et un fondu à
//! l'apparition comme à la disparition. Les modificateurs plus rares (turbulence, collisions,
//! rotation des particules, courbes de couleur) sont ignorés ; ils modulent un résultat, ils ne
//! le créent pas.
//!
//! # Intégration au reste du renderer
//!
//! Chaque système devient un lot de dessin ordinaire : un quad unitaire, et une instance par
//! particule dont la matrice l'oriente face à la caméra. Le tampon d'instances étant déjà
//! réécrit à chaque image par le culling, faire varier les particules ne coûte rien de plus.
//! Le lot est dimensionné une fois pour toutes à la capacité du système ; les emplacements
//! inutilisés reçoivent une matrice nulle, donc des triangles dégénérés que le GPU rejette.

use crate::formats::nif::{
    self, EmitterShape, FloatTrack, NifParticleSystem, NodeMotion, ParticleColorCurve, ParticleSpin,
};

use super::puffs::{self, Volume};
use super::shaders::{self, InstanceRaw, ModelVertex};

/// Une particule vivante.
struct Particle {
    position: [f32; 3],
    velocity: [f32; 3],
    age: f32,
    life: f32,
    radius: f32,
    /// Vignette de la texture montrée par cette particule, tirée à sa naissance.
    frame: u16,
    /// Angle dans le plan de l'écran, et sa vitesse, en radians et radians par seconde.
    angle: f32,
    spin: f32,
    /// Ce qui distingue sa volute des voisines, quand elle est en volume.
    seed: f32,
}

/// Générateur pseudo-aléatoire xorshift.
///
/// Volontairement déterministe et propre à chaque système : deux exécutions du moteur produisent
/// exactement la même scène, ce qui est indispensable pour comparer deux captures d'écran.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        // Un état nul est un point fixe du xorshift : on l'évite.
        Self(seed | 1)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Flottant dans [0, 1).
    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u32 << 24) as f32
    }

    /// Flottant dans [-1, 1).
    fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

/// Un système de particules placé dans le monde, prêt à être simulé.
pub struct ParticleSystem {
    origin: [f32; 3],
    /// Position de l'émetteur au repos, avant que son animation ne le déplace.
    origin_rest: [f32; 3],
    origin_local: [f32; 3],
    /// Nœuds animés qui portent l'émetteur, et la partie linéaire de la matrice de la référence
    /// (ses trois colonnes) qui ramène leur déplacement en coordonnées monde.
    motion: Vec<NodeMotion>,
    motion_basis: [[f32; 3]; 3],
    /// Repère de l'émetteur exprimé en coordonnées monde (colonnes = axes X, Y, Z).
    axes: [[f32; 3]; 3],
    shape: EmitterShape,
    /// Surface de naissance d'un `NiPSysMeshEmitter`, dans le repère de l'émetteur.
    ///
    /// Chaque triangle est précédé de l'aire cumulée de ceux qui le précèdent : tirer un nombre
    /// dans `[0, aire totale)` et chercher où il tombe répartit alors les naissances
    /// uniformément sur la surface, et non uniformément sur le *nombre* de triangles — ce qui
    /// entasserait les particules là où le maillage est finement découpé.
    surface: Vec<(f32, [[f32; 3]; 3])>,
    surface_area: f32,
    /// Rayon de la surface de naissance autour de l'origine, pour la sphère englobante.
    surface_extent: f32,
    speed: f32,
    speed_variation: f32,
    declination: f32,
    declination_variation: f32,
    planar_angle: f32,
    planar_angle_variation: f32,
    radius: f32,
    radius_variation: f32,
    life_span: f32,
    life_span_variation: f32,
    gravity: [f32; 3],
    grow_time: f32,
    fade_time: f32,
    base_scale: f32,
    color: [f32; 4],
    /// Dégradé porté par le fichier. Quand il est là, c'est lui qui décide de la couleur et de
    /// l'opacité ; sinon on retombe sur le fondu de repli de `opacity`.
    color_curve: Option<ParticleColorCurve>,
    /// Opacité de l'ensemble du système au fil du temps, et l'horloge qui la parcourt.
    ///
    /// Elle ne se confond pas avec le dégradé : celui-ci décrit ce que devient **une** particule
    /// en vieillissant, celle-là si le système est allumé du tout. Une bourrasque de sable qui
    /// souffle trois secondes sur quarante-cinq n'a pas d'autre façon de se décrire.
    alpha: FloatTrack,
    elapsed: f32,
    /// Particules par seconde, déduite de la capacité et de la durée de vie.
    birth_rate: f32,
    capacity: usize,
    /// Vignettes de la texture (`[u, largeur, v, hauteur]`), et la rotation des particules.
    atlas: Vec<[f32; 4]>,
    spin: Option<ParticleSpin>,
    /// Drapeaux de matériau de chaque particule : additive ou non, éclairée ou non.
    flags: u32,
    /// Fumée ou feu montrés en volume, à l'échelle du monde. `None` : la photo du jeu.
    volume: Option<Volume>,

    particles: Vec<Particle>,
    /// Fraction de particule restant à faire naître, reportée d'une image à l'autre : sans elle,
    /// un débit inférieur à une particule par image ne produirait jamais rien.
    pending: f32,
    rng: Rng,
}

impl ParticleSystem {
    /// Instancie un système décrit par un NIF à l'endroit où une référence le place.
    ///
    /// `model_matrix` est la transformation monde de la référence, en colonnes.
    pub fn instantiate(system: &NifParticleSystem, model_matrix: &[[f32; 4]; 4]) -> Self {
        let origin = transform_point(model_matrix, system.origin);
        let scale = column_length(model_matrix, 0).max(1e-3);

        // Repère de l'émetteur : sa rotation propre, composée avec celle de la référence.
        let axes = std::array::from_fn(|axis| {
            let local = [system.rotation[0][axis], system.rotation[1][axis], system.rotation[2][axis]];
            normalize(transform_direction(model_matrix, local))
        });

        let life_span = system.life_span.max(0.05);
        let volume = puffs::volume(system).map(|volume| match volume {
            Volume::Flame { wide, tall } => Volume::Flame { wide: wide * scale, tall: tall * scale },
            Volume::Plume(plume) => Volume::Plume(plume.placed(|v| transform_direction(model_matrix, v), scale)),
            smoke => smoke,
        });
        // Un feu ou un panache est un seul volume.
        let capacity = if matches!(volume, Some(Volume::Flame { .. } | Volume::Plume(_))) { 1 } else { system.max_particles.max(1) as usize };

        // La surface d'émission arrive à l'échelle du fichier ; celle de la référence s'y ajoute
        // comme pour les dimensions des autres émetteurs.
        let mut surface_area = 0.0;
        let mut surface_extent: f32 = 0.0;
        let surface = system
            .emitter_mesh
            .iter()
            .map(|triangle| {
                let scaled: [[f32; 3]; 3] =
                    std::array::from_fn(|corner| std::array::from_fn(|axis| triangle[corner][axis] * scale));
                let before = surface_area;
                surface_area += triangle_area(&scaled);
                surface_extent = surface_extent.max(scaled.iter().copied().map(length).fold(0.0, f32::max));
                (before, scaled)
            })
            .collect();

        Self {
            origin,
            origin_rest: origin,
            origin_local: system.origin,
            motion: system.motion.clone(),
            motion_basis: std::array::from_fn(|axis| {
                let column = model_matrix[axis];
                [column[0], column[1], column[2]]
            }),
            axes,
            shape: scale_shape(system.emitter, scale),
            surface,
            surface_area,
            surface_extent,
            speed: system.speed * scale,
            speed_variation: system.speed_variation * scale,
            declination: system.declination,
            declination_variation: system.declination_variation,
            planar_angle: system.planar_angle,
            planar_angle_variation: system.planar_angle_variation,
            radius: (system.radius * scale).max(0.5),
            radius_variation: system.radius_variation * scale,
            life_span,
            life_span_variation: system.life_span_variation,
            gravity: transform_direction(model_matrix, system.gravity),
            grow_time: system.grow_time,
            fade_time: system.fade_time,
            base_scale: system.base_scale,
            color: system.color,
            // Le dégradé est écrit en gamma, comme celui des flammes : lu tel quel, la « fumée noire »
            // de Primm sortait beige.
            color_curve: match volume {
                Some(Volume::Smoke { .. }) => system.color_curve.map(puffs::linear),
                _ => system.color_curve,
            },
            alpha: system.alpha.clone(),
            elapsed: 0.0,
            // Le débit vient du fichier quand il s'y trouve. Le repli — remplir exactement le
            // tampon sur une durée de vie — donne toujours un système saturé, alors que les
            // artistes dimensionnent la capacité très large : c'est la différence entre une
            // volute de fumée et un mur opaque. On plafonne quand même au repli, sinon un
            // débit élevé déborderait du tampon prévu.
            birth_rate: system
                .birth_rate
                .unwrap_or(f32::INFINITY)
                .min(capacity as f32 / system.max_life()),
            capacity,
            atlas: system.atlas.clone(),
            spin: system.spin,
            flags: volume.map_or(particle_flags(system), Volume::flags),
            volume,
            particles: Vec::with_capacity(capacity),
            pending: 0.0,
            // La position dans le monde sert de graine : deux exemplaires du même effet posés à
            // deux endroits n'auront pas des particules synchronisées.
            rng: Rng::new(seed_from_position(origin)),
        }
    }

    /// Le rang de son pipeline parmi ceux des volumes.
    pub(super) fn volume_rank(&self) -> Option<usize> {
        self.volume.map(|volume| match volume {
            Volume::Smoke { .. } => 0,
            Volume::Flame { .. } => 1,
            Volume::Plume(_) => 2,
        })
    }

    /// Simule d'avance une vie entière : la pièce où l'on entre a déjà sa fumée au plafond.
    pub(super) fn settle(&mut self) {
        const STEP: f32 = 1.0 / 20.0;
        for _ in 0..((self.max_life() / STEP).ceil() as usize).min(400) {
            self.step(STEP);
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Durée de vie maximale d'une particule : c'est le temps qu'il faut simuler pour atteindre
    /// le régime permanent.
    pub fn max_life(&self) -> f32 {
        self.life_span + self.life_span_variation.abs()
    }

    /// Sphère englobante conservatrice : aucune particule ne peut en sortir de son vivant.
    ///
    /// Elle est calculée une fois et sert au culling de tout le système d'un bloc. Tester chaque
    /// particule séparément coûterait plus cher que de dessiner le quad.
    pub fn bounds(&self, system: &NifParticleSystem) -> ([f32; 3], f32) {
        let life = system.max_life();
        let gravity_norm = length(self.gravity);
        let travel = system.max_speed() * life + 0.5 * gravity_norm * life * life;
        let emitter_extent = match self.shape {
            EmitterShape::Point => 0.0,
            EmitterShape::Box { width, height, depth } => {
                0.5 * (width * width + height * height + depth * depth).sqrt()
            }
            EmitterShape::Sphere { radius } => radius,
            EmitterShape::Cylinder { radius, height } => (radius * radius + 0.25 * height * height).sqrt(),
        };
        if let Some(Volume::Flame { wide, tall }) = self.volume {
            return ([self.origin_rest[0], self.origin_rest[1], self.origin_rest[2] + 0.45 * tall], (1.45 * wide).hypot(0.6 * tall));
        }
        if let Some(Volume::Plume(plume)) = &self.volume {
            let (middle, radius) = plume.sphere();
            return (std::array::from_fn(|k| self.origin_rest[k] + middle[k]), radius);
        }
        let particle_extent = self.radius + self.radius_variation.abs();
        let emitter_extent = emitter_extent.max(self.surface_extent);
        // Le parcours de l'émetteur compte au même titre que celui des particules : sans lui,
        // le tourbillon sortirait de sa propre sphère au bout de deux secondes de chemin.
        let scale = length([self.motion_basis[0][0], self.motion_basis[0][1], self.motion_basis[0][2]]);
        let wander = nif::motion_reach(&self.motion, self.origin_local, 0.0) * scale.max(1e-3);
        (self.origin_rest, emitter_extent + travel + particle_extent + wander)
    }

    /// Dans l'amorce, l'œil ne bouge pas. On garde chaque pas de simulation,
    /// mais on ne prépare les carrés qu'au dernier tour de ce système avant
    /// l'image. Une fumée lointaine n'a pas forcément son tour au dernier pas.
    pub(super) fn advance_for_frame(&mut self, dt: f32, owed: &mut f32, turn: usize, pace: usize, remaining: usize) -> bool {
        *owed += dt;
        if !turn.is_multiple_of(pace) {
            return false;
        }
        self.step(std::mem::take(owed));
        remaining < pace
    }

    /// Fait avancer la simulation de `dt` secondes.
    pub fn step(&mut self, dt: f32) {
        self.elapsed += dt.max(0.0);
        if matches!(self.volume, Some(Volume::Flame { .. } | Volume::Plume(_))) {
            return;
        }

        // L'émetteur suit le nœud qui le porte quand celui-ci est animé. Seules les naissances
        // en dépendent : les particules déjà vivantes gardent leur trajectoire propre, et c'est
        // ce décalage qui fait la traînée d'un tourbillon de poussière.
        if let Some(pose) = nif::compose_motion(&self.motion, self.elapsed) {
            let moved = pose.apply_point(self.origin_local);
            let offset: [f32; 3] = std::array::from_fn(|a| moved[a] - self.origin_local[a]);
            self.origin = std::array::from_fn(|axis| {
                self.origin_rest[axis]
                    + self.motion_basis[0][axis] * offset[0]
                    + self.motion_basis[1][axis] * offset[1]
                    + self.motion_basis[2][axis] * offset[2]
            });
        }

        // Vieillissement et retrait des mortes. `swap_remove` change l'ordre, ce qui est sans
        // importance : les particules sont indépendantes et le rendu additif ne dépend pas de
        // l'ordre de dessin.
        let mut i = 0;
        while i < self.particles.len() {
            let p = &mut self.particles[i];
            p.age += dt;
            p.angle += p.spin * dt;
            if p.age >= p.life {
                self.particles.swap_remove(i);
                continue;
            }
            for axis in 0..3 {
                p.velocity[axis] += self.gravity[axis] * dt;
                p.position[axis] += p.velocity[axis] * dt;
            }
            i += 1;
        }

        self.pending += self.birth_rate * dt;
        while self.pending >= 1.0 && self.particles.len() < self.capacity {
            self.pending -= 1.0;
            let particle = self.spawn();
            self.particles.push(particle);
        }
        // Si le tampon est plein, le reliquat n'a pas à s'accumuler : il produirait une rafale
        // au premier emplacement libéré.
        if self.particles.len() >= self.capacity {
            self.pending = self.pending.min(1.0);
        }
    }

    fn spawn(&mut self) -> Particle {
        let local_position = match self.shape {
            // Une surface d'émission l'emporte sur le point : c'est le cas des
            // `NiPSysMeshEmitter`, que le format range comme des émetteurs sans dimensions.
            EmitterShape::Point if self.surface_area > 0.0 => self.spawn_on_surface(),
            EmitterShape::Point => [0.0; 3],
            EmitterShape::Box { width, height, depth } => [
                self.rng.signed() * width * 0.5,
                self.rng.signed() * height * 0.5,
                self.rng.signed() * depth * 0.5,
            ],
            EmitterShape::Sphere { radius } => {
                // Racine cubique de l'aléa : sans elle les particules s'entassent au centre.
                let r = radius * self.rng.unit().cbrt();
                let direction = self.random_direction();
                [direction[0] * r, direction[1] * r, direction[2] * r]
            }
            EmitterShape::Cylinder { radius, height } => {
                let r = radius * self.rng.unit().sqrt();
                let angle = self.rng.unit() * std::f32::consts::TAU;
                [r * angle.cos(), r * angle.sin(), self.rng.signed() * height * 0.5]
            }
        };

        // Direction d'émission : `declination` est l'écart à l'axe Z de l'émetteur,
        // `planar_angle` la rotation autour de ce même axe.
        let declination = self.declination + self.rng.signed() * self.declination_variation;
        let planar = self.planar_angle + self.rng.signed() * self.planar_angle_variation;
        let (sd, cd) = declination.sin_cos();
        let (sp, cp) = planar.sin_cos();
        let local_direction = [sd * cp, sd * sp, cd];

        let speed = (self.speed + self.rng.signed() * self.speed_variation).max(0.0);
        let life = (self.life_span + self.rng.signed() * self.life_span_variation).max(0.05);
        let radius = (self.radius + self.rng.signed() * self.radius_variation).max(0.5);
        // Tirés après le reste, et seulement s'ils servent : un système sans vignettes ni
        // rotation garde exactement la même suite de particules qu'avant.
        let frame = match self.atlas.len() {
            0 | 1 => 0,
            n => ((self.rng.unit() * n as f32) as usize).min(n - 1) as u16,
        };
        let (angle, spin) = match self.spin {
            None => (0.0, 0.0),
            Some(s) => {
                let angle = s.angle + self.rng.signed() * s.angle_variation;
                let speed = s.speed + self.rng.signed() * s.speed_variation;
                let sign = if s.random_sign && self.rng.unit() < 0.5 { -1.0 } else { 1.0 };
                (angle, speed * sign)
            }
        };

        // Lue dans les tirages déjà faits : un de plus changerait la suite des particules.
        let seed = (life * 91.7 + radius * 3.3).fract();
        Particle {
            seed,
            position: self.to_world(local_position),
            velocity: {
                let d = self.to_world_direction(local_direction);
                [d[0] * speed, d[1] * speed, d[2] * speed]
            },
            age: 0.0,
            life,
            radius,
            frame,
            angle,
            spin,
        }
    }

    /// Un point tiré uniformément sur la surface d'émission.
    ///
    /// Le triangle est choisi proportionnellement à son aire, puis le point à l'intérieur par
    /// coordonnées barycentriques. Le repli sur la racine carrée est la transformation qui rend
    /// ce tirage uniforme : sans elle, les points s'entasseraient vers le premier sommet.
    fn spawn_on_surface(&mut self) -> [f32; 3] {
        let target = self.rng.unit() * self.surface_area;
        let at = self
            .surface
            .partition_point(|(before, _)| *before <= target)
            .saturating_sub(1);
        let (_, triangle) = self.surface[at.min(self.surface.len() - 1)];

        let u = self.rng.unit().sqrt();
        let v = self.rng.unit();
        let (a, b, c) = (1.0 - u, u * (1.0 - v), u * v);
        std::array::from_fn(|axis| {
            triangle[0][axis] * a + triangle[1][axis] * b + triangle[2][axis] * c
        })
    }

    fn random_direction(&mut self) -> [f32; 3] {
        let z = self.rng.signed();
        let angle = self.rng.unit() * std::f32::consts::TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();
        [r * angle.cos(), r * angle.sin(), z]
    }

    fn to_world(&self, local: [f32; 3]) -> [f32; 3] {
        let d = self.to_world_direction(local);
        [self.origin[0] + d[0], self.origin[1] + d[1], self.origin[2] + d[2]]
    }

    fn to_world_direction(&self, local: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|axis| {
            self.axes[0][axis] * local[0] + self.axes[1][axis] * local[1] + self.axes[2][axis] * local[2]
        })
    }

    /// Écrit une instance par emplacement du lot : un quad face caméra pour chaque particule
    /// vivante, une matrice dégénérée pour les emplacements libres. Renvoie le nombre de
    /// particules vivantes, qui occupent toujours le début du tableau — l'appelant n'a besoin
    /// de soumettre que celles-là.
    ///
    /// `right` et `up` sont les axes de l'écran en coordonnées monde. Les orienter ainsi plutôt
    /// que vers la caméra donne des quads tous coplanaires à l'écran, ce qui évite qu'ils se
    /// coupent entre eux quand ils se chevauchent.
    pub fn write_instances(&self, right: [f32; 3], up: [f32; 3], out: &mut [InstanceRaw]) -> usize {
        debug_assert_eq!(out.len(), self.capacity);
        match self.volume {
            Some(Volume::Flame { wide, tall }) => {
                let half = (1.45 * wide).hypot(0.5 * tall);
                let middle = [self.origin[0], self.origin[1], self.origin[2] + 0.45 * tall];
                let shown = if self.alpha.is_empty() { 1.0 } else { self.alpha.sample(self.elapsed).clamp(0.0, 1.0) };
                let seed = ((self.origin[0] * 0.37 + self.origin[1] * 0.73) * 0.1).fract().abs();
                let tint = [255, 255, 255, to_u8(self.color[3] * shown)];
                out[0] = puffs::quad(middle, half, self.origin, wide, [tall, seed], tint, self.flags);
                return usize::from(shown > 0.0);
            }
            Some(Volume::Plume(plume)) => {
                out[0] = plume.instance(self.origin, ((self.origin[0] * 0.37 + self.origin[1] * 0.73) * 0.1).fract().abs(), self.flags);
                return 1;
            }
            Some(Volume::Smoke { color, opacity, .. }) => return self.write_puffs(right, up, color, opacity, out),
            None => {}
        }

        for (slot, instance) in out.iter_mut().enumerate() {
            let Some(p) = self.particles.get(slot) else {
                *instance = InstanceRaw {
                    // Échelle nulle mais **w = 1** : les quatre sommets tombent sur le même
                    // point du monde, le triangle a une aire nulle et le rasteriseur le rejette.
                    // Une matrice entièrement nulle donnerait `w = 0` après projection, donc une
                    // division par zéro : le comportement est indéfini et certains pilotes
                    // traçaient une ligne en travers de l'écran.
                    model_matrix: [
                        [0.0, 0.0, 0.0, 0.0],
                        [0.0, 0.0, 0.0, 0.0],
                        [0.0, 0.0, 0.0, 0.0],
                        [self.origin[0], self.origin[1], self.origin[2], 1.0],
                    ],
                    alpha_threshold: 0.0,
                    flags: self.flags,
                    tint: [0; 4],
                    ..Default::default()
                };
                continue;
            };

            let size = p.radius * self.growth(p) * 2.0;
            let color = self.color_at(p);
            // La rotation tourne les deux axes de l'écran l'un vers l'autre : le quad reste face
            // caméra, seule son orientation dans ce plan change.
            let (sin, cos) = p.angle.sin_cos();
            let across: [f32; 3] = std::array::from_fn(|k| (right[k] * cos + up[k] * sin) * size);
            let along: [f32; 3] = std::array::from_fn(|k| (up[k] * cos - right[k] * sin) * size);
            let [u, width, v, height] = self.atlas.get(p.frame as usize).copied().unwrap_or([0.0, 1.0, 0.0, 1.0]);

            *instance = InstanceRaw {
                model_matrix: [
                    [across[0], across[1], across[2], 0.0],
                    [along[0], along[1], along[2], 0.0],
                    [0.0, 0.0, 0.0, 0.0],
                    [p.position[0], p.position[1], p.position[2], 1.0],
                ],
                alpha_threshold: 0.0,
                flags: self.flags,
                tint: color.map(to_u8),
                uv_matrix: [width, 0.0, 0.0, height],
                uv_offset: [u, v],
                ..Default::default()
            };
        }

        self.particles.len().min(out.len())
    }

    /// Les bouffées vivantes, de la plus lointaine à la plus proche : elles se cachent l'une l'autre.
    fn write_puffs(&self, right: [f32; 3], up: [f32; 3], color: [f32; 3], opacity: f32, out: &mut [InstanceRaw]) -> usize {
        let away = [right[1] * up[2] - right[2] * up[1], right[2] * up[0] - right[0] * up[2], right[0] * up[1] - right[1] * up[0]];
        let depth = |p: &Particle| p.position[0] * away[0] + p.position[1] * away[1] + p.position[2] * away[2];
        let mut order: Vec<&Particle> = self.particles.iter().collect();
        order.sort_unstable_by(|a, b| depth(a).total_cmp(&depth(b)));
        let mut written = 0;
        for p in order {
            let mut tint = self.color_at(p);
            for (channel, matter) in tint.iter_mut().zip(color) {
                *channel *= matter;
            }
            tint[3] *= opacity;
            if tint[3] < 0.004 {
                continue;
            }
            let radius = p.radius * self.growth(p);
            // Vue de près, une boule déborde du disque de même rayon.
            out[written] = puffs::quad(p.position, radius * 1.12, p.position, radius, [p.age / p.life, p.seed], tint.map(to_u8), self.flags);
            written += 1;
        }
        written
    }

    /// Facteur de taille : une particule part de `base_scale`, atteint sa pleine taille en
    /// `grow_time`, puis revient sur `fade_time`.
    fn growth(&self, p: &Particle) -> f32 {
        self.base_scale + (1.0 - self.base_scale) * self.maturity(p)
    }

    /// Où en est cette croissance, de 0 à 1.
    fn maturity(&self, p: &Particle) -> f32 {
        let mut factor = 1.0f32;
        if self.grow_time > 0.0 && p.age < self.grow_time {
            factor = factor.min(p.age / self.grow_time);
        }
        if self.fade_time > 0.0 {
            let remaining = p.life - p.age;
            if remaining < self.fade_time {
                factor = factor.min(remaining / self.fade_time);
            }
        }
        factor.clamp(0.0, 1.0)
    }

    /// Couleur et opacité d'une particule à son âge courant.
    ///
    /// La couleur de l'émetteur module celle du dégradé, comme dans le moteur d'origine : c'est
    /// ce qui permet à deux exemplaires du même effet d'être teintés différemment.
    fn color_at(&self, p: &Particle) -> [f32; 4] {
        let mut color = self.color;
        match &self.color_curve {
            Some(curve) => {
                let sampled = curve.sample(p.age / p.life.max(1e-3));
                for channel in 0..4 {
                    color[channel] *= sampled[channel];
                }
            }
            None => color[3] *= self.opacity(p),
        }
        // Puis l'opacité du système entier, qui éteint tout quand le fichier le veut.
        if !self.alpha.is_empty() {
            color[3] *= self.alpha.sample(self.elapsed).clamp(0.0, 1.0);
        }
        color
    }

    /// Opacité de repli, pour les systèmes sans dégradé. Sans `NiPSysGrowFadeModifier` on
    /// applique quand même un fondu en fin de vie : une particule qui disparaît d'un coup se
    /// remarque bien plus qu'une qui s'efface.
    fn opacity(&self, p: &Particle) -> f32 {
        if self.grow_time > 0.0 || self.fade_time > 0.0 {
            return self.maturity(p);
        }
        let remaining = (p.life - p.age) / p.life;
        remaining.clamp(0.0, 1.0).min(1.0)
    }
}

/// Le quad unitaire partagé par toutes les particules, dans le plan XY et centré sur l'origine.
pub fn quad_mesh() -> (Vec<ModelVertex>, Vec<u32>) {
    let corners = [
        ([-0.5, -0.5], [0.0, 1.0]),
        ([0.5, -0.5], [1.0, 1.0]),
        ([0.5, 0.5], [1.0, 0.0]),
        ([-0.5, 0.5], [0.0, 0.0]),
    ];
    let vertices = corners
        .into_iter()
        .map(|([x, y], uv)| ModelVertex {
            position: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv,
            color: shaders::OPAQUE_WHITE,
        })
        .collect();
    (vertices, vec![0, 1, 2, 0, 2, 3])
}

/// Les drapeaux de matériau des particules d'un système.
///
/// Un système additif **émet** sa lumière — flammes, étincelles, halos — et le brouillard doit
/// l'éteindre au loin au lieu de la griser : sans le drapeau additif, les feux de camp lointains
/// se couvraient du gris du brouillard ajouté au fond, et brillaient d'autant plus qu'ils
/// étaient loin. Un système mélangé par alpha **cache** ce qu'il y a derrière : fumée, vapeur,
/// poussière. Celui-là reçoit la lumière de la scène, même quand son matériau se dit « sans
/// éclairage » — c'est le cas de la vapeur de Helios One, qui sinon restait blanche en pleine
/// nuit.
pub fn particle_flags(system: &NifParticleSystem) -> u32 {
    match system.additive {
        true => shaders::MATERIAL_PARTICLE | shaders::MATERIAL_UNLIT | shaders::MATERIAL_ADDITIVE,
        false => shaders::MATERIAL_PARTICLE,
    }
}

// --- Utilitaires ----------------------------------------------------------------------------

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Aire d'un triangle : la moitié de la norme du produit vectoriel de deux de ses côtés.
fn triangle_area(t: &[[f32; 3]; 3]) -> f32 {
    let u: [f32; 3] = std::array::from_fn(|i| t[1][i] - t[0][i]);
    let v: [f32; 3] = std::array::from_fn(|i| t[2][i] - t[0][i]);
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    length(cross) * 0.5
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = length(v);
    if len > 1e-6 { [v[0] / len, v[1] / len, v[2] / len] } else { [0.0, 0.0, 1.0] }
}

fn column_length(m: &[[f32; 4]; 4], column: usize) -> f32 {
    length([m[column][0], m[column][1], m[column][2]])
}

fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| m[0][axis] * p[0] + m[1][axis] * p[1] + m[2][axis] * p[2] + m[3][axis])
}

pub(super) fn transform_direction(m: &[[f32; 4]; 4], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| m[0][axis] * v[0] + m[1][axis] * v[1] + m[2][axis] * v[2])
}

fn scale_shape(shape: EmitterShape, scale: f32) -> EmitterShape {
    match shape {
        EmitterShape::Point => EmitterShape::Point,
        EmitterShape::Box { width, height, depth } => EmitterShape::Box {
            width: width * scale,
            height: height * scale,
            depth: depth * scale,
        },
        EmitterShape::Sphere { radius } => EmitterShape::Sphere { radius: radius * scale },
        EmitterShape::Cylinder { radius, height } => EmitterShape::Cylinder {
            radius: radius * scale,
            height: height * scale,
        },
    }
}

/// Graine dérivée de la position, pour désynchroniser deux exemplaires d'un même effet.
fn seed_from_position(p: [f32; 3]) -> u64 {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    for value in p {
        seed ^= value.to_bits() as u64;
        seed = seed.wrapping_mul(0x0100_0000_01B3);
    }
    seed
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn identity() -> [[f32; 4]; 4] {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }

    pub(in crate::render) fn sample_system() -> NifParticleSystem {
        NifParticleSystem {
            origin: [10.0, 20.0, 30.0],
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            max_particles: 40,
            birth_rate: None,
            awaits_trigger: false,
            texture: Some("textures\\effects\\fumee.dds".into()),
            additive: true,
            emitter: EmitterShape::Point,
            speed: 100.0,
            speed_variation: 0.0,
            declination: 0.0,
            declination_variation: 0.0,
            planar_angle: 0.0,
            planar_angle_variation: 0.0,
            color: [1.0, 1.0, 1.0, 1.0],
            radius: 8.0,
            radius_variation: 0.0,
            life_span: 2.0,
            life_span_variation: 0.0,
            gravity: [0.0, 0.0, 0.0],
            grow_time: 0.0,
            fade_time: 0.0,
            base_scale: 0.0,
            color_curve: None,
            emitter_mesh: Vec::new(),
            alpha: FloatTrack::default(),
            motion: Vec::new(),
            atlas: Vec::new(),
            spin: None,
        }
    }

    #[test]
    fn priming_keeps_each_emitters_last_turn_and_its_pending_time() {
        let model = sample_system();
        for pace in [1, 2, 4] {
            for offset in 0..pace {
                let run = |prime| {
                    let mut system = ParticleSystem::instantiate(&model, &identity());
                    let mut instances = vec![InstanceRaw::default(); system.capacity()];
                    let mut owed = 0.0;
                    let mut writes = 0;
                    for step in 1..=63 {
                        let left = if prime { 63 - step } else { 0 };
                        if system.advance_for_frame(1.0 / 30.0, &mut owed, step + offset, pace, left) {
                            system.write_instances([1., 0., 0.], [0., 0., 1.], &mut instances);
                            writes += 1;
                        }
                    }
                    (bytemuck::cast_slice::<_, u8>(&instances).to_vec(), owed, writes)
                };
                let (all, elapsed, count) = run(false);
                let (last, pending, writes) = run(true);
                assert!(count > 1);
                assert_eq!(writes, 1);
                assert_eq!(pending, elapsed);
                assert!(all == last);
            }
        }
    }

    /// Une bourrasque qui ne souffle qu'un instant doit s'éteindre le reste du temps.
    ///
    /// C'est le cas de `SandDust02`, posée le long des routes de la Mojave : sa courbe plafonne à
    /// 5 % d'opacité pendant trois secondes puis reste nulle les trente-neuf autres. Sans la
    /// jouer, ses cent particules de trois cents unités de large faisaient un mur beige permanent.
    #[test]
    fn an_alpha_track_switches_the_whole_system_off() {
        let mut description = sample_system();
        description.alpha = FloatTrack::from_keys(vec![(0.0, 0.0), (1.0, 0.05), (2.0, 0.0), (45.0, 0.0)]);

        let mut system = ParticleSystem::instantiate(&description, &identity());
        for _ in 0..20 {
            system.step(0.05);
        }
        let lit = system.color_at(&system.particles[0])[3];
        assert!((0.01..0.06).contains(&lit), "au sommet de la courbe : {lit}");

        // Puis la bourrasque retombe, et le système doit devenir invisible.
        for _ in 0..200 {
            system.step(0.05);
        }
        assert!(system.color_at(&system.particles[0])[3] < 1e-3, "la bourrasque doit s'éteindre");
    }

    /// Le débit doit remplir le tampon sans le dépasser : c'est tout l'intérêt de le déduire de
    /// la capacité plutôt que de le deviner.
    #[test]
    fn population_settles_at_capacity() {
        let description = sample_system();
        let mut system = ParticleSystem::instantiate(&description, &identity());
        for _ in 0..300 {
            system.step(1.0 / 30.0);
        }
        assert_eq!(system.particles.len(), system.capacity, "le régime permanent remplit le tampon");
    }

    /// Une particule sans vitesse ni gravité ne doit pas bouger ; avec une gravité, elle doit
    /// tomber.
    #[test]
    fn gravity_accelerates_particles_downwards() {
        let mut description = sample_system();
        description.speed = 0.0;
        description.gravity = [0.0, 0.0, -100.0];
        let mut system = ParticleSystem::instantiate(&description, &identity());

        system.step(0.1);
        let start = system.particles[0].position[2];
        for _ in 0..10 {
            system.step(0.1);
        }
        assert!(system.particles[0].position[2] < start, "la particule doit descendre");
    }

    /// Les particules naissent à l'origine du système, transformée par la référence.
    #[test]
    fn particles_spawn_at_the_transformed_origin() {
        let mut matrix = identity();
        matrix[3] = [1000.0, 0.0, 0.0, 1.0]; // translation de la référence
        let description = sample_system();
        let mut system = ParticleSystem::instantiate(&description, &matrix);

        system.step(0.05);
        let p = &system.particles[0];
        assert!((p.position[0] - 1010.0).abs() < 1e-3);
        assert!((p.position[1] - 20.0).abs() < 1e-3);
    }

    /// Un `NiPSysMeshEmitter` sème ses particules **sur toute** la surface qu'il désigne.
    ///
    /// C'est ce qui distingue un tourbillon de poussière d'un mur beige : les dix-neuf volutes du
    /// tourbillon de la Mojave font trois cent trente unités de large chacune, et naître au même
    /// point les empile jusqu'à l'opacité au lieu de les étaler sur les huit cents unités du cône.
    #[test]
    fn a_mesh_emitter_spreads_its_births_over_the_whole_surface() {
        let mut description = sample_system();
        description.max_particles = 200;
        description.speed = 0.0;
        // Un grand triangle horizontal, à l'écart de l'origine de l'émetteur.
        description.emitter_mesh = vec![[[0.0, 0.0, 0.0], [400.0, 0.0, 0.0], [0.0, 400.0, 0.0]]];

        let mut system = ParticleSystem::instantiate(&description, &identity());
        for _ in 0..200 {
            system.step(0.05);
        }
        assert!(system.particles.len() > 50, "il faut des particules pour mesurer quoi que ce soit");

        let spread = system
            .particles
            .iter()
            .map(|p| (p.position[0] - description.origin[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(spread > 100.0, "les naissances restent groupées : étalement de {spread:.0} unités");

        // Et elles restent bien *sur* la surface : le triangle est à Z constant.
        for p in &system.particles {
            assert!(
                (p.position[2] - description.origin[2]).abs() < 1e-2,
                "une particule est née hors du triangle, en z = {}",
                p.position[2]
            );
        }
    }

    /// Les emplacements libres donnent des triangles d'aire nulle, écartés par le GPU sans coût
    /// de remplissage — mais avec `w = 1`, sinon la projection divise par zéro et le résultat
    /// est un artefact visible au lieu d'un triangle rejeté.
    #[test]
    fn unused_slots_produce_degenerate_quads() {
        let description = sample_system();
        let mut system = ParticleSystem::instantiate(&description, &identity());
        system.step(0.05);

        let mut instances = vec![InstanceRaw::default(); system.capacity()];
        system.write_instances([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], &mut instances);

        assert_ne!(instances[0].model_matrix[3][3], 0.0, "la particule vivante a une instance");

        let free = instances[system.capacity() - 1].model_matrix;
        assert_eq!(free[3][3], 1.0, "le point homogène doit rester valide");
        for column in &free[..3] {
            assert_eq!(*column, [0.0; 4], "aucune extension : les 4 sommets se superposent");
        }
    }

    /// Le quad doit être orienté par les axes de l'écran, à la taille de la particule.
    #[test]
    fn quads_face_the_screen_axes() {
        let description = sample_system(); // rayon 8 -> côté 16
        let mut system = ParticleSystem::instantiate(&description, &identity());
        system.step(0.05);

        let mut instances = vec![InstanceRaw::default(); system.capacity()];
        system.write_instances([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], &mut instances);

        let m = instances[0].model_matrix;
        assert!((m[0][1] - 16.0).abs() < 1e-3, "l'axe horizontal du quad suit `right`");
        assert!((m[1][2] - 16.0).abs() < 1e-3, "l'axe vertical du quad suit `up`");
    }

    /// Deux systèmes posés à des endroits différents ne doivent pas produire exactement la même
    /// séquence, sinon un effet répété donne un motif visible.
    #[test]
    fn systems_at_different_positions_diverge() {
        let mut a_description = sample_system();
        a_description.speed_variation = 50.0;
        let mut b_description = a_description.clone();
        b_description.origin = [500.0, 20.0, 30.0];

        let mut a = ParticleSystem::instantiate(&a_description, &identity());
        let mut b = ParticleSystem::instantiate(&b_description, &identity());
        for _ in 0..20 {
            a.step(0.05);
            b.step(0.05);
        }

        let speed_a = length(a.particles[0].velocity);
        let speed_b = length(b.particles[0].velocity);
        assert!((speed_a - speed_b).abs() > 1e-3, "les deux systèmes doivent diverger");
    }
}
