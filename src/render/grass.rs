//! L'herbe : où elle pousse, et ce qu'on en montre.
//!
//! Le jeu sème peu et s'arrête à 4 500 unités, soixante mètres. On sème quatre fois plus, sur toute la
//! carte, et chaque touffe a sa propre portée : le champ s'éclaircit avec la distance au lieu de finir sur
//! une ligne. Près des yeux on voit toutes les couches, au loin il ne reste que celle du jeu.

use std::f32::consts::TAU;

use super::*;

/// Quelques traces dans le semis. Seule la copie dessinée d'une touffe s'incline :
/// les racines et les grappes de visibilité ne bougent jamais.
#[derive(Default)]
pub(in crate::render) struct Trail {
    steps: std::collections::VecDeque<Step>,
    // Un bit par case, sur 32 lignes qui se répètent. Une case cochée
    // demande seulement de vérifier la distance exacte aux pas.
    near: [u32; 32],
}

struct Step {
    at: [f32; 3],
    along: [f32; 2],
    age: f32,
    strength: f32,
}

impl Trail {
    pub(in crate::render) const REACH: f32 = 1200.0;

    /// Une trace sur vingt unités parcourues (28 cm), quel que soit le débit d'images.
    /// Ne pas relier deux positions éloignées : ce peut être une téléportation ou une porte.
    fn touch(&mut self, at: [f32; 3], [vx, vy, _]: [f32; 3]) {
        let speed = vx.hypot(vy);
        if !(8.0..=1200.0).contains(&speed) || !at.iter().all(|p| p.is_finite()) {
            return;
        }
        if self.steps.iter().rev().take_while(|s| s.age < 0.16).any(|s| {
            (0..3).map(|i| (s.at[i] - at[i]).powi(2)).sum::<f32>() < 20. * 20.
        }) {
            return;
        }
        if self.steps.len() == 64 {
            self.steps.pop_front();
        }
        self.steps.push_back(Step { at, along: [vx / speed, vy / speed], age: 0., strength: 0. });
    }

    const RADIUS: f32 = 64.;

    fn band(value: f32) -> usize {
        // La troncature élargit la case qui traverse zéro. Deux positions
        // à moins d'un rayon restent dans la même bande ou deux voisines.
        (value / Self::RADIUS) as i32 as usize & 31
    }

    pub(in crate::render) fn advance(&mut self, dt: f32) {
        self.near = [0; 32];
        self.steps.retain_mut(|step| {
            step.age += dt;
            // Le brin cède en 80 ms, puis remonte en une seconde sans coup sec à la fin.
            let t = (1.08 - step.age).clamp(0., 1.);
            step.strength = (step.age / 0.08).min(1.) * t * t * (3. - 2. * t);
            if t > 0. {
                // Seule cette case et ses huit voisines peuvent contenir un
                // brin à moins d'un rayon. Les nouveaux pas gardent un
                // poids nul jusqu'à ce premier passage.
                let y = Self::band(step.at[1]);
                let bit = 1u32 << Self::band(step.at[0]);
                let span = bit | bit.rotate_left(1) | bit.rotate_right(1);
                for row in [y + 31, y, y + 1] {
                    self.near[row & 31] |= span;
                }
            }
            t > 0.
        });
    }

    /// Incliner l'axe vertical dans le sens du pas et de part et d'autre de la jambe.
    /// L'herbe est semée debout, à un lacet près : à hauteur zéro, rien ne se déplace.
    pub(in crate::render) fn bend(&self, blade: &mut shaders::InstanceRaw, distance: f32) {
        if self.steps.is_empty() || distance > Self::REACH {
            return;
        }
        let matrix = &mut blade.model_matrix;
        let [x, y, z, _] = matrix[3];
        if self.near[Self::band(y)] & (1 << Self::band(x)) == 0 {
            return;
        }
        let (mut dx, mut dy, mut total, mut peak) = (0., 0., 0., 0.0f32);
        for step in &self.steps {
            let [a, b, h] = step.at;
            // La touffe s'étale autour de son pied. Le seuil vertical évite de coucher
            // le champ sous un pont quand on marche sur le tablier.
            let q = ((x - a).powi(2) + (y - b).powi(2)) / (Self::RADIUS * Self::RADIUS) + ((z - h) / 42.).powi(2);
            if q >= 1. {
                continue;
            }
            let w = (1. - q).powi(2) * step.strength;
            let [u, v] = step.along;
            let side = ((y - b) * u - (x - a) * v) / 18.;
            let force = w / (1. + side * side).sqrt();
            dx += (u - side * v) * force;
            dy += (v + side * u) * force;
            total += w;
            peak = peak.max(w);
        }
        if total > 0. {
            // Deux passants ne plient pas le brin deux fois. L'axe garde sa longueur.
            let amount = peak * 0.88 / total;
            let (a, b) = (dx * amount, dy * amount);
            let height = matrix[2][2];
            matrix[2] = [height * a, height * b, height * (1. - a * a - b * b).max(0.).sqrt(), 0.];
        }
    }

    /// Le jour passe entre les brins dès qu'on quitte le pied de la touffe. La prise
    /// au vent de sa pointe va de 31 à 191 selon l'espèce. Le seuil de la carte
    /// dépend de cette prise, même si aucun pas ne plie la touffe.
    pub(in crate::render) fn bend_shadow(&self, blade: &mut shaders::InstanceRaw, distance: f32, hold: u8) {
        self.bend(blade, distance);
        blade.lod_fade = f32::from(hold) / 255.0 * 0.1;
    }
}

impl Renderer {
    pub(crate) fn brush_grass(&mut self, feet: [f32; 3], velocity: [f32; 3]) {
        if self.here == 0 {
            self.trail.touch(feet, velocity);
        }
    }
}

/// La carte i reprend la plage de i−1 tant qu'elle en reçoit toutes les
/// touffes. L'ordre est indifférent dans une carte qui ne garde que la
/// profondeur minimale.
pub(in crate::render) fn cast<const N: usize>(
    lists: &mut [Vec<shaders::InstanceRaw>; N],
    shares: &mut u32,
    hit: u32,
    blade: shaders::InstanceRaw,
) {
    // Le bit i de shares indique que la carte i reprend la plage de i−1.
    // Lui ajouter la touffe serait un doublon si la précédente la prend.
    let inherited = *shares & (hit << 1);
    let broken = inherited & !hit;
    if broken != 0 {
        // Première exception dans le lot. Rendre à chaque carte concernée
        // son ancien préfixe avant d'inscrire la nouvelle touffe.
        for slot in (1..N).rev() {
            if broken & (1 << slot) == 0 {
                continue;
            }
            let (before, here) = lists.split_at_mut(slot);
            for i in (0..slot).rev() {
                here[0].extend_from_slice(&before[i]);
                if *shares & (1 << i) == 0 {
                    break;
                }
            }
        }
        *shares &= !broken;
    }
    let mut own = hit & !inherited;
    while own != 0 {
        lists[own.trailing_zeros() as usize].push(blade);
        own &= own - 1;
    }
}

/// Position, orientation et échelle, comme pour une référence du plugin.
type Tuft = ([f32; 3], [f32; 3], f32);

/// Décalage de chaque couche, en cases.
const LAYERS: [[f32; 2]; 4] = [[0.0, 0.0], [0.5, 0.5], [0.5, 0.0], [0.0, 0.5]];

/// Le rang d'une touffe : sa couche, plus une fraction tirée de sa position. Celles de rang inférieur à 1
/// sont celles du jeu.
pub(super) fn rank(position: [f32; 3], rotation: [f32; 3]) -> f32 {
    (rotation[2] / TAU).floor().clamp(0.0, LAYERS.len() as f32 - 1.0) + hash_position(position)
}

/// Ce que l'option « Herbe » montre du semis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::render) struct Lawn {
    /// Portée et fondu du jeu, lus dans ses réglages.
    pub origin: (f32, f32),
    pub level: u8,
}

impl Default for Lawn {
    fn default() -> Self {
        Self { origin: (DEFAULT_GRASS_FADE_START + DEFAULT_GRASS_FADE_RANGE, DEFAULT_GRASS_FADE_RANGE), level: 0 }
    }
}

impl Lawn {
    /// Couches montrées, et portée en multiples de celle du jeu. Le deuxième niveau atteint à peu près le
    /// maximum que le jeu s'autorise (`fGrassMaxStartFadeDistance`, 7 000 unités).
    const LEVELS: [(f32, f32); 3] = [(1.0, 1.0), (2.0, 1.8), (4.0, 3.0)];
    /// La touffe la plus fragile s'efface à cette part de la portée.
    const FRAIL: f32 = 0.35;

    fn level(self) -> (f32, f32) {
        Self::LEVELS[usize::from(self.level).min(Self::LEVELS.len() - 1)]
    }

    /// Où finit le champ, et la largeur de son fondu.
    pub fn range(self) -> (f32, f32) {
        let far = self.level().1;
        (self.origin.0 * far, self.origin.1 * far)
    }

    /// Où s'efface la touffe de ce rang : `(fin, largeur du fondu)`. `None` si l'option la cache.
    fn reach(self, rank: f32) -> Option<(f32, f32)> {
        let layers = self.level().0;
        let (end, band) = self.range();
        let share = match rank {
            r if r >= layers => return None,
            r if r < 1.0 => 1.0,
            r => 1.0 - (1.0 - Self::FRAIL) * (r - 1.0) / (layers - 1.0),
        };
        Some((end * share, band * share))
    }

    /// Le fondu de cette touffe à cette distance, dans le code de `InstanceRaw::lod_fade`.
    pub fn fade(self, rank: f32, distance: f32) -> Option<f32> {
        let (end, band) = self.reach(rank)?;
        let gone = (distance - end + band) / band;
        (gone < 1.0).then_some(if gone > 0.0 { -gone } else { 1.0 })
    }

    /// Porte-t-elle encore son ombre ? Au milieu du fondu, comme le reste du décor.
    pub fn casts(self, rank: f32, distance: f32) -> bool {
        self.reach(rank).is_some_and(|(end, band)| distance < end - band * 0.5)
    }
}

impl Renderer {
    /// Ajoute de l'herbe : le `lod_fade` de chaque instance porte son rang.
    pub(super) fn add_grass(&mut self, upload: GroupUpload) {
        let hold = upload.vertices.iter().map(|v| v.color[3]).max().unwrap_or(u8::MAX);
        let before = self.groups.len();
        self.add_group(upload);
        for group in &mut self.groups[before..] {
            group.grass = true;
            group.grass_hold = hold;
        }
    }

    /// Change ce qu'on montre de l'herbe, sans rien ressemer.
    pub(in crate::render) fn set_lawn(&mut self, level: u8) {
        if self.lawn.level == level {
            return;
        }
        self.lawn.level = level;
        let (end, band) = self.lawn.range();
        for group in self.groups.iter_mut().filter(|group| group.grass) {
            (group.visible_to, group.fade_band) = (end, band);
        }
        // La portée des grappes se recalcule à la prochaine image.
        self.first_reach.clear();
    }
}

/// Côté d'une case de semis quand le `.ini` du jeu est introuvable (`[Grass] iMinGrassSize`).
const DEFAULT_GRASS_SIZE: f32 = 80.0;

/// Nombre d'herbes qu'une texture de sol peut semer, faute de mieux (`iMaxGrassTypesPerTexure`).
const DEFAULT_GRASS_TYPES: usize = 2;

/// Distance à laquelle l'herbe commence à s'effacer (`fGrassDefaultStartFadeDistance`).
const DEFAULT_GRASS_FADE_START: f32 = 3500.0;

/// Largeur de la bande sur laquelle elle finit de disparaître (`fGrassFadeRange`).
const DEFAULT_GRASS_FADE_RANGE: f32 = 1000.0;

/// Ce que le semis a produit, pour le compte rendu et pour le rendu lui-même.
#[derive(Default)]
pub(super) struct GrassSown {
    pub clumps: usize,
    pub cells: usize,
    /// Maillage semé -> amplitude de variation de teinte de l'espèce (`GRAS.DATA`).
    ///
    /// C'est aussi ce qui identifie l'herbe plus loin dans le chargement : ses lots ne
    /// s'effacent pas comme un rocher mais à la distance que le moteur lui réserve.
    pub models: HashMap<String, f32>,
}

/// Sème l'herbe des textures de sol sur le relief, et verse les touffes dans `by_model`.
///
/// L'herbe de Fallout n'est placée par aucune référence : le plugin dit seulement quelles textures
/// de sol en portent (`LTEX.GNAM`) et comment chaque plante se comporte (`GRAS`), et c'est le
/// moteur qui la dissémine. Deux jeux de règles se rencontrent donc ici.
///
/// Du **plugin** viennent la densité, les pentes admissibles, la dispersion autour du point de
/// grille et la variation de taille. De la **configuration du moteur** vient la maille du semis :
/// `[Grass] iMinGrassSize` donne le côté d'une case, 80 unités dans New Vegas — c'est le réglage
/// que les moddeurs abaissent à 20 pour épaissir la végétation, ce qui confirme qu'il s'agit bien
/// du pas de la grille et non d'autre chose. La densité se lit alors comme la chance, sur 255,
/// qu'une case porte une touffe : 25 pour l'herbe verte du Mojave, soit une case sur dix.
///
/// Les touffes rejoignent `by_model` comme n'importe quel rocher. Elles profitent ainsi sans un
/// mot de plus de la lecture parallèle des maillages, de la déduplication des textures, de
/// l'instanciation et du culling par grappes — un seul appel de dessin pour des milliers de brins.
///
/// La première couche est celle du jeu, au tirage près. Les trois suivantes reprennent ses règles entre
/// ses cases, la deuxième au centre : à deux couches le semis est un quinconce, à quatre une grille de
/// 40 unités. L'option « Herbe » les montre ou les cache, voir [`Lawn`].
pub(super) fn sow_grass(
    contents: &esm::EsmContents,
    lands: &[&esm::Land],
    settings: &ini::Ini,
    tile_size: f32,
    by_model: &mut ModelPlacements,
) -> GrassSown {
    let size = settings.float("Grass", "iMinGrassSize", DEFAULT_GRASS_SIZE).clamp(8.0, 512.0);
    let max_types = settings
        .float("Grass", "iMaxGrassTypesPerTexure", DEFAULT_GRASS_TYPES as f32)
        .clamp(1.0, 8.0) as usize;
    // Opacité minimale qu'une texture doit atteindre en un point pour y semer. Le jeu la laisse
    // à zéro : le moindre soupçon de la texture suffit.
    let threshold = settings.float("Grass", "fTexturePctThreshold", 0.0).clamp(0.0, 1.0);

    let steps = (CELL_SIZE / size).round().max(1.0) as usize;
    let step = CELL_SIZE / steps as f32;

    if lands.is_empty() {
        return GrassSown::default();
    }
    // Une touffe peut franchir le bord du semis, même si la cellule voisine
    // ne porte pas d'herbe. N'indexer que les références aux reliefs chargés.
    let terrain: HashMap<_, _> = contents.lands.iter().map(|l| ((l.worldspace, l.grid), l)).collect();

    // Les cellules se sèment à part et se versent dans l'ordre : le champ ne dépend pas des fils.
    let fields: Vec<Vec<(&esm::Grass, Tuft)>> = lands
        .par_iter()
        .map(|land| {
            let coverage = grass_coverage(land, contents);
            let mut field = Vec::new();
            // Le second tirage de chaque case décide si l'espèce y pousse. Au-delà de la
            // densité maximale de la cellule, aucune ne pousse, quelle que soit la texture.
            let densest = coverage.keys()
                .flat_map(|texture| contents.land_grass[texture].iter().take(max_types))
                .filter_map(|id| contents.grasses.get(id))
                .map(|grass| grass.density)
                .max()
                .unwrap_or(0);
            if densest == 0 {
                return field;
            }
            let grid = TerrainGrid::new(land, tile_size);
            let mut adjacent = HashMap::new();
            for (layer, shift) in LAYERS.into_iter().enumerate() {
                for row in 0..steps {
                    for col in 0..steps {
                        // Graine dérivée de la cellule et de la case : deux exécutions sèment le même
                        // champ, et deux cases voisines ne se ressemblent pas.
                        let mut rng = GrassRng::new(land.grid, row + layer * steps, col);
                        let species = rng.unit();
                        let density = rng.unit() * 255.0;
                        if density >= f32::from(densest) {
                            continue;
                        }
                        let x = grid.origin[0] + (col as f32 + 0.5 + shift[0]) * step;
                        let y = grid.origin[1] + (row as f32 + 0.5 + shift[1]) * step;

                        // La texture qui domine ce point l'emporte : c'est elle qu'on voit au sol, et
                        // c'est donc la sienne qui doit décider de ce qui y pousse.
                        let Some((&texture, alpha)) = coverage
                            .iter()
                            .map(|(texture, alphas)| (texture, grid.sample_alpha(alphas, x, y)))
                            .max_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(b.0)))
                        else {
                            continue;
                        };
                        if alpha <= threshold {
                            continue;
                        }

                        let candidates = &contents.land_grass[&texture];
                        let candidates = &candidates[..candidates.len().min(max_types)];
                        let pick = (species * candidates.len() as f32) as usize;
                        let Some(grass) = contents.grasses.get(&candidates[pick.min(candidates.len() - 1)]) else {
                            continue;
                        };

                        if density >= f32::from(grass.density) {
                            continue;
                        }

                        // La dispersion écarte la touffe de son point de grille, sans quoi le semis
                        // dessinerait un damier régulier parfaitement visible au sol.
                        let spread = grass.position_range.clamp(0.0, size);
                        let (px, py) = (x + rng.signed() * spread, y + rng.signed() * spread);
                        // Ne décoder que les voisins atteints, au plus huit par cellule.
                        let at = ((px / CELL_SIZE).floor() as i32, (py / CELL_SIZE).floor() as i32);
                        let soil: &TerrainGrid = if at == land.grid {
                            &grid
                        } else if let Some(next) = terrain.get(&(land.worldspace, at)) {
                            adjacent.entry(at).or_insert_with(|| Box::new(TerrainGrid::new(next, tile_size)))
                        } else {
                            &grid
                        };
                        let (z, slope) = soil.height_and_slope(px, py);
                        if slope < grass.slope.0 || slope > grass.slope.1 {
                            continue;
                        }

                        let scale = (1.0 + rng.signed() * grass.height_range).clamp(0.25, 4.0);
                        // La couche voyage dans le lacet, en tours entiers : la touffe n'en tourne pas.
                        let yaw = (layer as f32 + rng.unit()) * TAU;
                        field.push((grass, ([px, py, z], [0.0, 0.0, yaw], scale)));
                    }
                }
            }
            field
        })
        .collect();

    let mut sown = GrassSown::default();
    for field in fields {
        sown.cells += usize::from(!field.is_empty());
        sown.clumps += field.len();
        for (grass, tuft) in field {
            match by_model.get_mut(&grass.model) {
                Some(tufts) => tufts.push(tuft),
                None => drop(by_model.insert(grass.model.clone(), vec![tuft])),
            }
            if !sown.models.contains_key(&grass.model) {
                sown.models.insert(grass.model.clone(), grass.color_range);
            }
        }
    }
    sown
}

/// Opacité de chaque texture **porteuse d'herbe** sur la grille d'une cellule.
///
/// Une texture de base couvre son quadrant en entier ; une couche peinte apporte son masque
/// `VTXT`. Les textures sans herbe sont écartées tout de suite : elles sont soixante-neuf sur
/// quatre-vingt-neuf, et les garder ferait comparer pour rien quatre-vingt-neuf tableaux par case.
fn grass_coverage(
    land: &esm::Land,
    contents: &esm::EsmContents,
) -> HashMap<u32, [[f32; LAND_GRID]; LAND_GRID]> {
    let mut coverage: HashMap<u32, [[f32; LAND_GRID]; LAND_GRID]> = HashMap::new();
    let sows = |texture: u32| {
        contents
            .land_grass
            .get(&texture)
            .is_some_and(|list| list.iter().any(|g| contents.grasses.contains_key(g)))
    };

    for (quadrant, base) in land.base_textures.iter().enumerate() {
        let Some(texture) = base.filter(|&t| sows(t)) else { continue };
        let (row0, col0) = quadrant_origin(quadrant);
        let alphas = coverage.entry(texture).or_insert([[0.0; LAND_GRID]; LAND_GRID]);
        for qr in 0..QUADRANT_SIDE {
            for qc in 0..QUADRANT_SIDE {
                alphas[row0 + qr][col0 + qc] = 1.0;
            }
        }
    }

    for layer in &land.layers {
        if !sows(layer.texture) {
            continue;
        }
        let (row0, col0) = quadrant_origin(layer.quadrant);
        let alphas = coverage.entry(layer.texture).or_insert([[0.0; LAND_GRID]; LAND_GRID]);
        for qr in 0..QUADRANT_SIDE {
            for qc in 0..QUADRANT_SIDE {
                let cell = &mut alphas[row0 + qr][col0 + qc];
                *cell = cell.max(layer.alphas[qr * QUADRANT_SIDE + qc]);
            }
        }
    }

    coverage
}

/// Portée de l'herbe : distance à laquelle elle disparaît, et largeur de son fondu.
///
/// Rien de tout cela n'est dans le plugin : c'est un réglage du moteur, que Fallout publie dans
/// `Fallout_default.ini` sous `[Grass]`. Le jeu commence à effacer l'herbe à 3 500 unités et a
/// fini 1 000 unités plus loin.
pub(super) fn grass_fade_range(settings: &ini::Ini) -> (f32, f32) {
    let start = settings
        .float("Grass", "fGrassDefaultStartFadeDistance", DEFAULT_GRASS_FADE_START)
        .clamp(256.0, 100_000.0);
    let band = settings
        .float("Grass", "fGrassFadeRange", DEFAULT_GRASS_FADE_RANGE)
        .clamp(64.0, 100_000.0);
    (start + band, band)
}

/// Générateur reproductible propre à une case de semis.
///
/// Le hasard du semis doit tenir dans la position : deux lancements du moteur doivent semer le
/// même champ, et un champ ne peut pas dépendre de l'ordre dans lequel les cellules sont lues.
struct GrassRng(u64);

impl GrassRng {
    fn new(cell: (i32, i32), row: usize, col: usize) -> Self {
        let mixed = (cell.0 as i64 as u64)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (cell.1 as i64 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
            ^ (row as u64).wrapping_mul(0x1656_67B1_9E37_79F9)
            ^ (col as u64).wrapping_mul(0x9E37_79B1_85EB_CA87);
        Self(mixed | 1)
    }

    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u32 << 24) as f32
    }

    fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::flat_land;
    use super::*;

    #[test]
    fn grass_shadow_copies_keep_the_opening_even_without_a_footstep() {
        let trail = Trail::default();
        for hold in 0..=u8::MAX {
            let mut blade = shaders::InstanceRaw { lod_fade: -0.5, ..Default::default() };
            trail.bend_shadow(&mut blade, Trail::REACH + 1.0, hold);
            assert_eq!(blade.lod_fade.to_bits(), (f32::from(hold) / 255.0 * 0.1).to_bits());
        }
    }

    #[test]
    fn grass_maps_keep_their_earlier_blades_when_a_late_one_breaks_the_chain() {
        let mut lists: [_; 3] = std::array::from_fn(|_| Vec::new());
        let mut shares = 0b110;
        let mut push = |id, hit| {
            let blade = shaders::InstanceRaw { flags: id, ..Default::default() };
            cast(&mut lists, &mut shares, hit, blade);
        };
        // Le bit de poids faible représente la première carte.
        push(1, 0b111);
        push(2, 0b110);
        push(3, 0b100);
        // La dernière carte refuse cette touffe. Elle doit récupérer les
        // deux premières, dont une partagée avec la première carte.
        push(4, 0b011);
        assert_eq!(shares, 0b010);
        assert_eq!(lists[0].len(), 2);
        assert_eq!(lists[1].len(), 1);
        let mut last: Vec<_> = lists[2].iter().map(|b| b.flags).collect();
        last.sort_unstable();
        assert_eq!(last, [1, 2, 3]);
    }

    #[test]
    fn a_passage_parts_the_grass_without_uprooting_it_then_fades() {
        let mut trail = Trail::default();
        trail.touch([0.; 3], [200., 0., 0.]);
        trail.advance(0.1);
        for side in [-18., 18.] {
            let plant = shaders::create_instance_raw([0., side, 0.], [0., 0., 1.4], 1.3, 0.5, 0);
            let mut bent = plant;
            trail.bend(&mut bent, 15.);
            let [x, y, z, _] = bent.model_matrix[2];
            assert!(x > 0. && y * side > 0. && z < 1.3);
            assert!((x * x + y * y + z * z - 1.3f32.powi(2)).abs() < 1e-5);
            for i in [0, 1, 3] {
                assert_eq!(bent.model_matrix[i], plant.model_matrix[i]);
            }
        }
        let mut blade = shaders::InstanceRaw::default();
        trail.advance(1.);
        trail.bend(&mut blade, 0.);
        assert_eq!(blade.model_matrix, shaders::InstanceRaw::default().model_matrix);
    }

    #[test]
    fn a_step_reaches_across_the_corner_of_a_grass_square() {
        let mut trail = Trail::default();
        for x in [320., 410., 500., 590.] {
            trail.touch([x, 0., 0.], [180., 0., 0.]);
        }
        // Tester les coins du motif et la bande centrale plus large.
        for edge in [-2048., 0., 2048.] {
            trail.touch([edge - 1., edge - 1., 0.], [180., 0., 0.]);
            trail.advance(0.1);
            let blade = shaders::create_instance_raw([edge + 1., edge + 1., 0.], [0.; 3], 1., 0.5, 0);
            let mut here = blade;
            trail.bend(&mut here, 30.);
            assert!(here.model_matrix[2][0] > 0.8);
            assert_eq!(here.model_matrix[3], blade.model_matrix[3]);
            let mut far = blade;
            far.model_matrix[3][0] += 2048.;
            trail.bend(&mut far, 30.);
            assert_eq!(far.model_matrix[2], blade.model_matrix[2]);
        }
    }

    #[test]
    fn the_field_below_a_bridge_stays_upright() {
        let mut trail = Trail::default();
        for speed in [0., f32::NAN, 50_000.] {
            trail.touch([0.; 3], [speed, 0., 0.]);
        }
        assert!(trail.steps.is_empty());
        trail.touch([0., 0., 100.], [200., 0., 0.]);
        trail.advance(0.1);
        let mut blade = shaders::InstanceRaw::default();
        trail.bend(&mut blade, 0.);
        assert_eq!(blade.model_matrix, shaders::InstanceRaw::default().model_matrix);
    }

    #[test]
    fn one_step_does_not_get_stronger_at_high_frame_rates() {
        let inclined = |frames| {
            let mut trail = Trail::default();
            for _ in 0..frames {
                trail.touch([0.; 3], [0., 82., 0.]);
                trail.advance(0.1 / frames as f32);
            }
            let mut blade = shaders::InstanceRaw::default();
            trail.bend(&mut blade, 40.);
            blade.model_matrix[2][1]
        };
        assert!(inclined(3) > 0.8);
        assert!((inclined(3) - inclined(15)).abs() < 1e-5);
    }


    /// Un plugin réduit à ce qu'il faut pour semer : une texture de sol, son herbe, sa cellule.
    fn grass_plugin(density: u8, slope: (f32, f32)) -> (esm::EsmContents, esm::Land) {
        let mut contents = esm::EsmContents::default();
        contents.land_grass.insert(7, vec![42]);
        contents.grasses.insert(
            42,
            esm::Grass {
                model: "landscape\\grass\\test.nif".into(),
                density,
                slope,
                position_range: 20.0,
                height_range: 0.3,
                color_range: 0.2,
            },
        );

        let mut land = flat_land(1000.0);
        land.base_textures = [Some(7); 4];
        (contents, land)
    }

    /// Le semis suit la densité du plugin : c'est elle, et le pas de la grille du moteur, qui
    /// donnent le nombre de touffes d'une cellule.
    #[test]
    fn grass_density_sets_how_much_is_sown() {
        let (contents, land) = grass_plugin(255, (0.0, 90.0));
        let mut placements: ModelPlacements = HashMap::new();
        let sown = sow_grass(&contents, &[&land], &ini::Ini::default(), 256.0, &mut placements);

        // Densité maximale : chaque case de 80 unités porte sa touffe, soit 51 x 51 par cellule.
        let steps = (CELL_SIZE / DEFAULT_GRASS_SIZE).round() as usize;
        assert_eq!(sown.clumps, LAYERS.len() * steps * steps);
        // Et la couche du jeu, une seule.
        let tufts = &placements["landscape\\grass\\test.nif"];
        assert_eq!(tufts.iter().filter(|(at, turn, _)| rank(*at, *turn) < 1.0).count(), steps * steps);
        assert_eq!(placements["landscape\\grass\\test.nif"].len(), sown.clumps);

        // Et rien du tout à densité nulle, sans que la texture cesse pour autant d'être peinte.
        let (contents, land) = grass_plugin(0, (0.0, 90.0));
        let mut placements: ModelPlacements = HashMap::new();
        assert_eq!(sow_grass(&contents, &[&land], &ini::Ini::default(), 256.0, &mut placements).clumps, 0);
    }

    #[test]
    fn a_rare_grass_keeps_its_draws_beside_a_denser_species() {
        let (mut contents, land) = grass_plugin(12, (0., 90.));
        let rare = contents.grasses[&42].model.clone();
        let other = "other.nif".to_string();
        contents.land_grass.get_mut(&7).unwrap().push(43);
        contents.grasses.insert(43, esm::Grass { model: other.clone(), ..contents.grasses[&42].clone() });
        let field = |contents: &esm::EsmContents| {
            let mut placed = ModelPlacements::new();
            sow_grass(contents, &[&land], &ini::Ini::default(), 256., &mut placed);
            placed
        };
        let sparse = field(&contents);
        contents.grasses.get_mut(&43).unwrap().density = 255;
        let dense = field(&contents);
        assert!(dense[&other].len() > sparse[&other].len() * 10);
        assert_eq!(dense[&rare], sparse[&rare]);
    }

    /// Une plante refuse les pentes que son record n'accepte pas — un terrain plat n'est donc
    /// semé que si l'intervalle contient zéro.
    #[test]
    fn grass_refuses_slopes_outside_its_range() {
        let (contents, land) = grass_plugin(255, (30.0, 90.0));
        let mut placements: ModelPlacements = HashMap::new();
        assert_eq!(
            sow_grass(&contents, &[&land], &ini::Ini::default(), 256.0, &mut placements).clumps,
            0,
            "une plante de versant ne pousse pas sur du plat"
        );
    }

    /// Les touffes se posent bien **sur** le relief, et se dispersent autour de leur case.
    #[test]
    fn grass_lands_on_the_terrain_and_scatters() {
        let (contents, land) = grass_plugin(255, (0.0, 90.0));
        let mut placements: ModelPlacements = HashMap::new();
        sow_grass(&contents, &[&land], &ini::Ini::default(), 256.0, &mut placements);
        let clumps = &placements["landscape\\grass\\test.nif"];

        // `flat_land(1000)` place le sol à 1000 x 8 unités : toutes les touffes doivent y être.
        assert!(clumps.iter().all(|&(pos, _, _)| (pos[2] - 8000.0).abs() < 1e-2));
        // Et deux touffes voisines ne doivent pas tomber sur une grille régulière.
        let offsets: Vec<f32> = clumps
            .iter()
            .take(64)
            .map(|&(pos, _, _)| (pos[0] / DEFAULT_GRASS_SIZE).fract())
            .collect();
        let spread = offsets.iter().cloned().fold(0.0f32, f32::max)
            - offsets.iter().cloned().fold(1.0f32, f32::min);
        assert!(spread > 0.3, "les touffes restent alignées sur la grille : {spread}");
    }

    #[test]
    fn scattered_grass_uses_the_height_and_slope_where_it_lands() {
        let (mut contents, mut land) = grass_plugin(255, (0., 90.));
        land.base_height = 0.;
        land.grid = (-2, 1);
        let seed = |contents: &esm::EsmContents| {
            let mut field = ModelPlacements::new();
            sow_grass(contents, &[&land], &ini::Ini::default(), 256., &mut field);
            field.remove(&contents.grasses[&42].model).unwrap()
        };
        // Sans voisin chargé, on garde la hauteur du bord.
        let flat = seed(&contents);
        assert!(flat.iter().all(|(p, _, _)| p[2] == 0.));
        for (east, north) in [(1, 0), (0, 1), (1, 1)] {
            let mut next = flat_land(0.);
            next.grid = (-2 + east, 1 + north);
            for (i, dz) in next.heights.iter_mut().enumerate() {
                *dz = if i % LAND_GRID != 0 { 8 * east as i8 } else if i > 0 { 4 * north as i8 } else { 0 };
            }
            contents.lands.push(next.clone());
            // La même case du deuxième monde ne doit pas prendre sa place.
            contents.lands.push(esm::Land { worldspace: 2, base_height: 900., ..next });
        }
        let growing = seed(&contents);
        assert_eq!(growing.len(), flat.len());
        let mut sides = [0usize; 4];
        for ((p, yaw, size), (prev, turn, scale)) in growing.iter().zip(&flat) {
            assert_eq!((&p[..2], yaw, size), (&prev[..2], turn, scale));
            let x = p[0] + CELL_SIZE;
            let y = p[1] - 2. * CELL_SIZE;
            let height = 0.5 * x.max(0.) + 0.25 * y.max(0.);
            assert!((p[2] - height).abs() < 0.001);
            sides[usize::from(x >= 0.) + 2 * usize::from(y >= 0.)] += 1;
        }
        assert!(sides.iter().all(|&count| count > 0));
        contents.grasses.get_mut(&42).unwrap().slope = (0., 1.);
        assert_eq!(seed(&contents).len(), sides[0]);
    }

    /// Au niveau « Origine », rien ne change : les touffes du jeu, à la portée du jeu. Plus haut, elles
    /// restent toutes, et les autres s'effacent d'autant plus tôt que leur rang est grand.
    #[test]
    fn the_original_lawn_stays_and_the_rest_thins_out() {
        let lawn = |level| Lawn { level, ..Lawn::default() };
        assert_eq!(lawn(0).range(), (4500.0, 1000.0));
        assert_eq!(lawn(0).fade(0.7, 3500.0), Some(1.0));
        assert_eq!(lawn(0).fade(0.7, 4000.0), Some(-0.5));
        assert_eq!(lawn(0).fade(0.7, 4500.0), None);
        assert_eq!(lawn(0).fade(1.2, 100.0), None);
        for level in 1..3 {
            let far = |rank| lawn(level).reach(rank).map(|(end, _)| end);
            assert_eq!(far(0.1), far(0.9));
            assert!(far(0.9) > far(1.2) && far(1.2) > far(1.8));
            assert!(far(1.99).unwrap() > 0.3 * lawn(level).range().0);
        }
        assert!(lawn(1).fade(2.1, 100.0).is_none() && lawn(2).fade(3.9, 100.0).is_some());
    }
}
