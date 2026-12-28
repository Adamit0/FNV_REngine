//! Ombres portées de l'astre directionnel : découpage en cascades et cadrage de la carte.
//!
//! Une ombre portée n'est qu'une question de visibilité : un point est à l'ombre si quelque chose
//! s'interpose entre lui et le soleil. La façon d'y répondre sans lancer de rayon est de dessiner
//! la scène **depuis le soleil**, en ne gardant que la profondeur : chaque texel de cette carte
//! retient la distance du premier obstacle rencontré dans cette direction. Il suffit ensuite, pour
//! chaque pixel de l'image, de comparer sa propre distance au soleil à celle qui est inscrite dans
//! la carte — plus loin, il est derrière quelque chose, donc à l'ombre.
//!
//! # Pourquoi des cascades
//!
//! Une cellule de Fallout New Vegas fait 4 096 unités et la portée de vue en dépasse 200 000. Une
//! carte unique couvrant tout ce que l'on voit donnerait, même en 2048 x 2048, cent unités par
//! texel — un mètre et demi. Les ombres y seraient des taches, et les objets sous le mètre n'en
//! projetteraient aucune.
//!
//! On découpe donc la profondeur de vue en **tranches**, chacune avec sa propre carte : la
//! première ne couvre que les premiers milliers d'unités et y consacre toute sa résolution, la
//! dernière s'étend au loin où trois pixels d'écran valent un texel. Au-delà de la dernière, les
//! ombres s'éteignent — à cette distance le brouillard les a de toute façon effacées.
//!
//! # Ce qui fait grouiller une carte d'ombre, et comment on l'évite
//!
//! Deux défauts guettent, et tous deux viennent du fait que la carte est refaite à chaque image.
//!
//! **Le halètement.** Si la boîte englobante est ajustée au plus près du tronc de vue, sa taille
//! change dès que la caméra tourne, donc la résolution effective change, donc tous les bords
//! d'ombre respirent. La parade est de cadrer sur la **sphère** englobante de la tranche et non sur
//! sa boîte : le rayon d'une sphère ne dépend que des deux distances et du champ de vue, jamais de
//! l'orientation. On y perd de la résolution — une sphère est plus grosse qu'un tronc de pyramide —
//! et c'est le prix d'une image stable.
//!
//! **Le grouillement.** Même à taille constante, un déplacement d'une fraction de texel décale
//! l'échantillonnage et fait bouillonner tous les contours. La parade est d'**ancrer le centre sur
//! la grille des texels** : la carte ne glisse plus continûment mais saute de texel en texel, et
//! chaque texel retombe exactement sur le même morceau de monde qu'à l'image d'avant.

use super::camera::{
    mat4_mul, orthographic_rh, vec3_cross, vec3_dot, vec3_normalize, Camera, Mat4,
};

/// Les cascades refaites à chaque image.
///
/// Trois est le compromis mesuré : chacune coûte une passe de géométrie complète, et le poste
/// dominant du moteur est déjà l'encodage des appels de dessin.
pub const CLOSE: usize = 3;

/// Toutes les cartes : celles de près, et celle du lointain.
pub const CASCADES: usize = CLOSE + 1;

/// La carte du lointain, la dernière.
///
/// Au-delà de quatre cellules, rien ne bouge et le soleil tourne à peine. Elle se cadre donc sur
/// l'endroit et non sur le regard, et se garde d'une image à l'autre : voir [`Far`].
pub const FAR: usize = CLOSE;

/// Portée de la carte du lointain : douze cellules, sept cents mètres.
///
/// Un texel y mesure 53 unités en 2 048 points, quand un pixel en couvre 21 à l'endroit où elle
/// prend la suite et 63 à celui où elle finit.
const FAR_DISTANCE: f32 = 12.0 * crate::formats::esm::CELL_SIZE;

/// De combien le joueur s'éloigne du centre de la carte du lointain avant qu'elle se refasse. Son
/// cadre déborde d'autant.
const FAR_STEP: f32 = crate::formats::esm::CELL_SIZE;

/// Cosinus de l'angle dont l'astre tourne avant qu'elle se refasse : un quart de degré. L'ombre d'un
/// immeuble de 4 000 unités n'aurait glissé que de 17, le tiers d'un texel.
const FAR_TURN: f32 = 0.999_990_5;

/// Rayon du plus petit projeteur lointain : les bâtiments, les grands arbres et les rochers, mais pas
/// les buissons, que la carte compterait par dizaines de milliers.
const FAR_CASTER: f32 = 250.0;

/// Portée des ombres, en unités du jeu : quatre cellules, soit environ deux cent trente mètres.
///
/// La faire porter plus loin ne coûterait pas seulement du temps : le rayon de la troisième cascade
/// grandirait d'autant, et les ombres de près y perdraient. La suite revient à la carte du lointain.
const DISTANCE: f32 = 4.0 * crate::formats::esm::CELL_SIZE;

/// Origine du découpage logarithmique. Le cadrage, lui, commence à l'œil.
const NEAR: f32 = 64.0;

/// Dosage entre découpage logarithmique et découpage uniforme.
///
/// Le logarithmique pur est optimal en théorie — chaque cascade y couvre la même fraction
/// d'angle solide — mais il concentre tout près de l'œil et laisse le lointain à une seule
/// tranche démesurée. L'uniforme fait l'inverse. Sept dixièmes vers le logarithmique est la
/// valeur d'usage, et elle donne ici des coupures à 1 900 et 5 100 unités.
const LAMBDA: f32 = 0.7;

/// Hauteur du plus haut projeteur qu'on accepte d'aller chercher hors du champ de vue, en unités.
///
/// Un objet situé hors du tronc de vue projette quand même son ombre dedans : la boîte de la
/// cascade doit donc être prolongée **du côté de l'astre**. De combien : une tour de hauteur `h`
/// pose son ombre à `h / sin(élévation)` d'elle-même, et c'est exactement la longueur dont il
/// faut reculer. Une cellule de haut couvre tout ce que la Mojave porte de bâti ; les falaises
/// sont du terrain, et le terrain est déjà dans la boîte.
const CASTER_HEIGHT: f32 = crate::formats::esm::CELL_SIZE;

/// Élévation en deçà de laquelle on cesse de rallonger la boîte.
///
/// C'est aussi celle où les ombres ont fini de s'éteindre (voir `strength`) : plus bas, elles
/// s'étirent à l'infini et la carte n'a plus la résolution de les décrire.
const MIN_ELEVATION: f32 = 0.15;

/// Rayon minimal d'un projeteur, en texels de sa tranche avant recouvrement.
///
/// Un objet plus petit qu'un texel ne peut rien inscrire de fiable dans la carte : selon
/// l'ancrage, son ombre apparaît ou disparaît d'une image à l'autre. Le rejeter n'est donc pas
/// seulement une économie, c'est ce qui empêche les cailloux et les touffes d'herbe de clignoter
/// dans le lointain — et comme le rayon des cascades croît vite, c'est aussi ce qui garde le coût
/// des dernières comparable à celui de la première.
const MIN_CASTER_TEXELS: f32 = 1.5;

/// Une tranche de la profondeur de vue, et la carte d'ombre qui la couvre.
#[derive(Clone)]
pub struct Cascade {
    /// Monde -> `(u, v, profondeur)` : ce que lit le shader d'éclairage.
    pub texture_matrix: Mat4,
    /// Monde -> clip : ce dans quoi la passe d'ombre dessine.
    pub view_proj: Mat4,
    /// Distance de vue jusqu'à laquelle cette cascade règne.
    pub split: f32,
    /// Côté monde d'un texel.
    pub texel: f32,
    /// Rayon en deçà duquel un objet ne vaut plus la peine d'être dessiné ici.
    pub min_caster: f32,
    /// Boîte englobante dans le repère tourné de la lumière.
    min: [f32; 3],
    max: [f32; 3],
}

impl Cascade {
    /// `true` si cette sphère peut inscrire quelque chose d'utile dans la cascade.
    ///
    /// Le centre est déjà exprimé dans le repère de la lumière — voir [`Cascades::to_light`],
    /// qui l'y amène une seule fois pour toutes les cascades.
    pub fn accepts(&self, light_space: [f32; 3], radius: f32) -> bool {
        radius >= self.min_caster
            && (0..3).all(|a| {
                light_space[a] + radius >= self.min[a] && light_space[a] - radius <= self.max[a]
            })
    }

    /// La sphère commune d'un bloc décide du niveau de détail. Une fois celui-ci
    /// choisi, ne soumettre que les lots de terrain qui touchent la carte.
    pub(super) fn overlaps_ground(&self, [lo, hi]: [[f32; 3]; 2]) -> bool {
        // La projection est orthographique. Sur chacun des deux axes de la carte,
        // les extrêmes d'une boîte se trouvent aux coins choisis par les signes.
        (0..2).all(|row| {
            let origin = self.view_proj[12 + row];
            let (mut low, mut high, mut scale) = (origin, origin, origin.abs());
            for a in 0..3 {
                let w = self.view_proj[4 * a + row];
                let (x, y) = (w * lo[a], w * hi[a]);
                low += x.min(y);
                high += x.max(y);
                scale += x.abs().max(y.abs());
            }
            // Laisser au GPU ses arrondis, même loin de l'origine du monde.
            let edge = 1.0 + 32.0 * f32::EPSILON * (1.0 + scale);
            !(high < -edge || low > edge)
        })
    }
}

/// La carte du lointain telle qu'elle a été dessinée la dernière fois.
#[derive(Clone)]
pub struct Far {
    cascade: Cascade,
    light: [f32; 3],
    center: [f32; 3],
}

impl Far {
    /// Vaut-elle encore, vue d'ici et sous cet astre ?
    fn holds(&self, eye: [f32; 3], light: [f32; 3]) -> bool {
        (0..3).map(|a| (eye[a] - self.center[a]).powi(2)).sum::<f32>() < FAR_STEP * FAR_STEP && vec3_dot(self.light, light) > FAR_TURN
    }
}

/// Les cascades d'une image, et le repère où se fait la sélection des projeteurs.
pub struct Cascades {
    /// Les trois axes du repère de la lumière, en lignes. Ils sont **partagés** par toutes les
    /// cascades — seule la boîte change d'une tranche à l'autre — si bien qu'un unique
    /// changement de repère par instance suffit à les tester toutes.
    rotation: [[f32; 3]; 3],
    pub slices: [Cascade; CASCADES],
    /// La carte du lointain est à redessiner : elle vient d'être recadrée.
    pub far_anew: Option<Far>,
}

impl Cascades {
    /// Cadre les cascades sur le champ de vue, pour un astre situé dans la direction donnée.
    ///
    /// `kept` est la carte du lointain des images précédentes, si elle est encore en mémoire vidéo.
    pub fn fit(camera: &Camera, toward_light: [f32; 3], resolution: u32, kept: Option<&Far>) -> Self {
        let rotation = light_basis(toward_light);
        let back = rotation[2];
        let side = resolution.max(1) as f32;

        // Rayon du cercle circonscrit à la section du tronc de vue, par unité de distance : la
        // demi-hauteur vaut `tan(fov/2)`, la demi-largeur autant fois le rapport d'aspect, et la
        // diagonale est leur hypoténuse.
        let tan_half = (camera.fovy * 0.5).tan();
        let aspect = camera.aspect.max(0.01);
        let spread = tan_half * (1.0 + aspect * aspect).sqrt();

        let far = DISTANCE.min(camera.zfar);
        let forward = camera.forward();
        let eye = camera.position;
        // De combien reculer la boîte pour attraper les projeteurs hors champ.
        let reach = CASTER_HEIGHT / back[2].abs().max(MIN_ELEVATION);

        // Comme dans mapped_shadow, la première carte sert dès l'œil et les suivantes
        // dès le dernier dixième de la tranche précédente. En visant, le champ resserré
        // ne laisse plus assez de marge pour ce fondu si on cadre à partir de la coupure.
        let (mut previous, mut start) = (0.0, 0.0);
        let close: [Cascade; CLOSE] = std::array::from_fn(|index| {
            let near_i = 0.9 * start + 0.1 * previous;
            let far_i = split_at(index + 1, far);

            // Sphère englobante de la tranche. Son centre est sur l'axe de vue, au point
            // équidistant des deux couronnes de coins ; quand ce point tombe au-delà de la
            // tranche — ce qui arrive dès que le champ est large — c'est la couronne lointaine
            // qui commande, et le centre se rabat sur elle.
            let sphere = |near: f32| {
                let d = (((1.0 + spread * spread) * (near + far_i) * 0.5).min(far_i)).max(near);
                let r = corner_distance(near, d, spread).max(corner_distance(far_i, d, spread));
                (d, r)
            };
            let (center_distance, radius) = sphere(near_i);
            let center: [f32; 3] =
                std::array::from_fn(|a| eye[a] + forward[a] * center_distance);

            let mut cascade = frame(&rotation, center, radius, far_i, side, reach);

            // Le recouvrement élargit la carte, sans devoir éliminer davantage de petits
            // projeteurs. Garder le seuil de la tranche avant recouvrement, sauf si le
            // rayon tomberait sous un texel réel sur une vue très courte.
            let (_, nominal) = sphere(if index == 0 { NEAR } else { start });
            let threshold = texel_size(nominal, side) * MIN_CASTER_TEXELS;
            cascade.min_caster = threshold.max(cascade.texel).min(cascade.min_caster);
            (previous, start) = (start, far_i);
            cascade
        });
        let light = vec3_normalize(toward_light);
        let (last, far_anew) = match kept.filter(|far| far.holds(eye, light)) {
            Some(far) => (far.cascade.clone(), None),
            None => {
                let far_end = FAR_DISTANCE.min(camera.zfar).max(far);
                let mut cascade = frame(&rotation, eye, far_end + FAR_STEP, far_end, side, reach);
                cascade.min_caster = cascade.min_caster.max(FAR_CASTER);
                (cascade.clone(), Some(Far { cascade, light, center: eye }))
            }
        };
        let [a, b, c] = close;
        Self { rotation, slices: [a, b, c, last], far_anew }
    }

    /// Amène un point monde dans le repère de la lumière, où toutes les cascades se testent.
    pub fn to_light(&self, point: [f32; 3]) -> [f32; 3] {
        rotate(&self.rotation, point)
    }

    /// La part de chaque carte que l'image peut lire. Une touffe hors champ peut
    /// ombrer le chemin devant nous : c'est dans le plan de la lumière qu'on coupe.
    pub(super) fn grass_slices(&self, camera: &Camera, height: u32, trail: f32) -> [Cascade; CASCADES] {
        let eye = self.to_light(camera.position);
        let forward = self.to_light(camera.forward());
        let (right, up) = camera.screen_axes();
        let (right, up) = (self.to_light(right), self.to_light(up));
        let tan = (camera.fovy * 0.5).tan();
        let mut slices = self.slices.clone();
        for slice in &mut slices[..CLOSE] {
            // Une rafale forcée peut dépasser le vent du fichier de réglages. Garder la
            // course d'un brin (128 unités), le relief, six texels pour la normale et le
            // filtre, et un pixel de l'image pour l'anticrénelage temporel.
            let extra = 128.0 + 16.0 + 6.0 * slice.texel + 2.0 * tan * slice.split / height.max(1) as f32;
            for a in 0..2 {
                let edge = tan * (camera.aspect.max(0.01) * right[a].abs() + up[a].abs());
                // De l'œil au fond de la tranche, fondu entre cartes compris. Garder l'herbe
                // qui peut ployer sous les pas, et toute la profondeur vers le soleil.
                let first = ((forward[a] - edge) * slice.split).min(-trail);
                let last = ((forward[a] + edge) * slice.split).max(trail);
                slice.min[a] = slice.min[a].max(eye[a] + first - extra);
                slice.max[a] = slice.max[a].min(eye[a] + last + extra);
            }
        }
        slices
    }

    /// Recopie les cascades dans l'uniforme de l'image.
    pub fn write(&self, uniform: &mut super::camera::FrameUniform, light: [f32; 3], strength: f32) {
        for (slot, cascade) in self.slices.iter().enumerate() {
            uniform.shadow_matrix[slot] = cascade.texture_matrix;
            uniform.shadow_splits[slot] = cascade.split;
            uniform.shadow_texels[slot] = cascade.texel;
        }
        uniform.shadow_light = [light[0], light[1], light[2], strength];
    }
}

/// Force des ombres portées par un astre à cette élévation.
///
/// Rasante, une lumière n'a plus d'ombre nette à donner : elles s'étirent sur des cellules
/// entières, la carte les décrit à quelques texels près, et la moindre imprécision devient une
/// bande sombre en travers du désert. On les éteint donc sous six degrés, en même temps que le
/// soleil : plus tôt, à 19 h 40, il perçait encore les murs et les collines pour les trois quarts
/// de sa force, et toute façade tournée vers l'ouest luisait.
pub fn strength(elevation: f32) -> f32 {
    let t = (elevation / 0.10).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// La réserve de deux texels de chaque côté laisse les autres pour la sphère.
fn texel_size(radius: f32, side: f32) -> f32 {
    2.0 * radius / (side - 4.0).max(1.0)
}

/// La carte qui couvre la sphère donnée, dans le repère de la lumière.
fn frame(rotation: &[[f32; 3]; 3], center: [f32; 3], radius: f32, split: f32, side: f32, reach: f32) -> Cascade {
    // La carte est un peu plus large que la sphère, de deux texels. C'est ce que réclame
    // l'ancrage juste en dessous : il déplace le centre de la boîte jusqu'à un texel, et
    // sans cette marge les coins les plus excentrés de la tranche déborderaient. Le côté
    // de la carte reste `2 x (rayon + 2 texels)`, donc le texel se déduit du rayon seul —
    // il ne dépend toujours que de la géométrie du champ de vue, jamais de l'orientation.
    let texel = texel_size(radius, side);
    let half = radius + 2.0 * texel;

    // Ancrage sur la grille des texels. Seuls les deux axes de l'écran de la lumière
    // comptent : le troisième est la profondeur, qui n'est pas échantillonnée.
    let mut anchored = rotate(rotation, center);
    // Un saut impair inverse le damier qui ajoure les ombres de l'herbe.
    // Au multiple de deux texels le plus proche, la marge reste d'un texel.
    let step = 2.0 * texel;
    anchored[0] = (anchored[0] / step).round() * step;
    anchored[1] = (anchored[1] / step).round() * step;

    // L'œil de la lumière, reculé jusqu'au bord de la boîte : la profondeur part alors de
    // zéro et occupe toute la plage utile.
    let depth = 2.0 * half + reach;
    let pulled_back = half + reach;
    let light_eye: [f32; 3] = std::array::from_fn(|a| {
        (0..3).map(|r| rotation[r][a] * anchored[r]).sum::<f32>() + rotation[2][a] * pulled_back
    });

    let view_proj = mat4_mul(
        &orthographic_rh(half, half, 0.0, depth),
        &light_view(rotation, light_eye),
    );

    Cascade {
        texture_matrix: mat4_mul(&CLIP_TO_TEXTURE, &view_proj),
        view_proj,
        split,
        texel,
        min_caster: texel * MIN_CASTER_TEXELS,
        min: [anchored[0] - half, anchored[1] - half, anchored[2] - half],
        max: [anchored[0] + half, anchored[1] + half, anchored[2] + half + reach],
    }
}

/// Bornes des tranches. `index` va de 0 (le plan proche) à [`CLOSE`] (la portée).
fn split_at(index: usize, far: f32) -> f32 {
    if index == 0 {
        return NEAR;
    }
    if index >= CLOSE {
        return far;
    }
    let t = index as f32 / CLOSE as f32;
    let logarithmic = NEAR * (far / NEAR).powf(t);
    let uniform = NEAR + (far - NEAR) * t;
    uniform + (logarithmic - uniform) * LAMBDA
}

/// Distance d'un coin de la section située à `distance` au centre de la sphère.
fn corner_distance(distance: f32, center: f32, spread: f32) -> f32 {
    let axial = distance - center;
    let radial = distance * spread;
    (axial * axial + radial * radial).sqrt()
}

/// Les trois axes du repère de la lumière, en lignes : droite, haut, et **vers l'astre**.
fn light_basis(toward_light: [f32; 3]) -> [[f32; 3]; 3] {
    let back = vec3_normalize(toward_light);
    // Une référence qui ne soit jamais colinéaire à la lumière : la verticale du monde, sauf
    // quand l'astre est au zénith, où l'on bascule sur l'est.
    let reference = match back[2].abs() > 0.999 {
        true => [1.0, 0.0, 0.0],
        false => [0.0, 0.0, 1.0],
    };
    let right = vec3_normalize(vec3_cross(reference, back));
    // `back` et `right` étant unitaires et orthogonaux, leur produit vectoriel l'est déjà.
    [right, vec3_cross(back, right), back]
}

fn rotate(basis: &[[f32; 3]; 3], point: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| vec3_dot(basis[axis], point))
}

/// Matrice de vue de la lumière : la rotation, puis le retour de l'œil à l'origine.
fn light_view(basis: &[[f32; 3]; 3], eye: [f32; 3]) -> Mat4 {
    let (r, u, b) = (basis[0], basis[1], basis[2]);
    [
        r[0], u[0], b[0], 0.0, //
        r[1], u[1], b[1], 0.0, //
        r[2], u[2], b[2], 0.0, //
        -vec3_dot(r, eye), -vec3_dot(u, eye), -vec3_dot(b, eye), 1.0,
    ]
}

/// Du volume de clip vers la texture : `x` et `y` passent de `[-1, 1]` à `[0, 1]`, et `y` se
/// retourne au passage — la première ligne d'une texture est en haut de l'écran. La profondeur,
/// elle, va déjà de 0 à 1 dans cette convention.
const CLIP_TO_TEXTURE: Mat4 = [
    0.5, 0.0, 0.0, 0.0, //
    0.0, -0.5, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.5, 0.5, 0.0, 1.0,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn test_camera() -> Camera {
        let mut camera = Camera::spawn([1000.0, -2000.0, 500.0], 16.0 / 9.0, 100_000.0);
        camera.yaw = 0.7;
        camera.pitch = -0.2;
        camera
    }

    /// Le soleil de dix heures : haut et vers le sud-est.
    fn sun() -> [f32; 3] {
        vec3_normalize([0.45, 0.35, 0.82])
    }

    /// Applique une matrice colonne-major à un point.
    fn project(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|row| {
            m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row]
        })
    }

    #[test]
    fn grass_outside_the_view_can_still_shadow_the_road() {
        let camera = Camera::spawn([0.0; 3], 16.0 / 9.0, 100_000.0);
        let cascades = Cascades::fit(&camera, [0.0, 1.0, 0.3], 2048, None);
        let clipped = cascades.grass_slices(&camera, 1080, 1200.0);
        let far = CLOSE - 1;
        // La caméra regarde vers +X, l'astre est côté +Y. La touffe derrière nous ne peut
        // rien ombrer à l'écran. Celle vers l'astre, hors champ elle aussi, le peut.
        let behind = cascades.to_light([-4000.0, 0.0, 0.0]);
        let aside = cascades.to_light([1000.0, 5000.0, 1500.0]);
        assert!(cascades.slices[far].accepts(behind, 100.0));
        assert!(!clipped[far].accepts(behind, 100.0));
        assert!(clipped[far].accepts(aside, 100.0));
        assert_eq!(clipped[FAR].min, cascades.slices[FAR].min);
        assert_eq!(clipped[FAR].max, cascades.slices[FAR].max);
    }

    #[test]
    fn grass_shadow_boxes_keep_the_screen_edges_and_filter() {
        let camera = test_camera();
        let cascades = Cascades::fit(&camera, sun(), 2048, None);
        let clipped = cascades.grass_slices(&camera, 1080, 1200.0);
        let (right, up) = camera.screen_axes();
        let forward = camera.forward();
        for (old, cut) in cascades.slices.iter().zip(&clipped).take(CLOSE) {
            for sx in [-1.0, 1.0] {
                for sy in [-1.0, 1.0] {
                    let h = old.split * (camera.fovy * 0.5).tan();
                    let corner = std::array::from_fn(|a| camera.position[a] + forward[a] * old.split
                        + h * (sx * camera.aspect * right[a] + sy * up[a]));
                    let at = cascades.to_light(corner);
                    for a in 0..2 {
                        assert!(cut.min[a] <= (at[a] - 5.0 * old.texel).max(old.min[a]));
                        assert!(cut.max[a] >= (at[a] + 5.0 * old.texel).min(old.max[a]));
                    }
                }
            }
        }
    }

    #[test]
    fn splits_grow_and_reach_the_stated_distance() {
        let far = DISTANCE;
        let mut previous = 0.0;
        for index in 0..=CLOSE {
            let split = split_at(index, far);
            assert!(split > previous, "la coupure {index} doit dépasser la précédente");
            previous = split;
        }
        assert!((split_at(CLOSE, far) - far).abs() < 1e-3);
    }

    /// Le cœur du cadrage : tout ce qui est dans la tranche doit retomber dans la carte. On
    /// teste les huit coins de chaque tranche, qui en sont les points les plus excentrés.
    #[test]
    fn every_corner_of_a_slice_lands_inside_its_map() {
        let camera = test_camera();
        let cascades = Cascades::fit(&camera, sun(), 2048, None);
        let (right, up) = camera.screen_axes();
        let forward = camera.forward();
        let tan_half = (camera.fovy * 0.5).tan();

        for (index, cascade) in cascades.slices[..CLOSE].iter().enumerate() {
            let near = split_at(index, DISTANCE);
            for &distance in &[near, cascade.split] {
                for &sx in &[-1.0f32, 1.0] {
                    for &sy in &[-1.0f32, 1.0] {
                        let half_h = distance * tan_half;
                        let half_w = half_h * camera.aspect;
                        let corner: [f32; 3] = std::array::from_fn(|a| {
                            camera.position[a]
                                + forward[a] * distance
                                + right[a] * sx * half_w
                                + up[a] * sy * half_h
                        });
                        let t = project(&cascade.texture_matrix, corner);
                        for axis in 0..2 {
                            assert!(
                                (0.0..=1.0).contains(&t[axis]),
                                "cascade {index} : le coin sort de la carte sur l'axe {axis} ({})",
                                t[axis]
                            );
                        }
                        assert!(
                            (0.0..=1.0).contains(&t[2]),
                            "cascade {index} : le coin sort de la plage de profondeur ({})",
                            t[2]
                        );
                    }
                }
            }
        }
    }

    /// En visant vers l'est, le soleil au sud, la profondeur se lit sur l'axe U des cartes.
    #[test]
    fn aiming_keeps_nearby_shadows_and_both_crossfades() {
        let mut camera = Camera::spawn([0.0; 3], 4.0 / 3.0, 100_000.0);
        camera.fovy = 23.0_f32.to_radians();
        let cascades = Cascades::fit(&camera, [0.0, -0.37, 0.93], 2048, None);
        let first = cascades.slices[0].split;
        let second = cascades.slices[1].split;
        // Tout près, puis dans chaque fondu lorsque la carte suivante compte déjà pour 20 %.
        let depth = [24.0, first * 0.92, second * 0.92 + first * 0.08];
        let points: [[f32; 3]; CLOSE] = std::array::from_fn(|i| {
            project(&cascades.slices[i].texture_matrix, [depth[i], 0.0, 0.0])
        });
        assert!(points.iter().flatten().all(|v| (0.0..=1.0).contains(v)), "{points:?}");
    }

    #[test]
    fn aiming_keeps_small_casters_across_the_two_blends() {
        let mut camera = Camera::spawn([0.0; 3], 4.0 / 3.0, 100_000.0);
        camera.fovy = 23.0_f32.to_radians();
        let cascades = Cascades::fit(&camera, [0.0, -0.37, 0.93], 512, None);
        let first = cascades.slices[0].split;
        let second = cascades.slices[1].split;
        // Juste au-dessus des anciens seuils, à l'œil, dans les deux fondus et au-delà.
        for (i, depth, radius) in [
            (0, 24.0, 6.25),
            (1, first * 0.92, 12.5),
            (2, second * 0.92 + first * 0.08, 42.0),
            (1, 3500.0, 12.5),
        ] {
            let at = cascades.to_light([depth, 0.0, 0.0]);
            let slice = &cascades.slices[i];
            assert!(slice.accepts(at, radius));
            assert!(!slice.accepts(at, radius - 1.0));
        }
    }

    /// La taille d'un texel ne doit dépendre que de la géométrie du champ de vue : si elle
    /// changeait avec l'orientation, tous les bords d'ombre haleteraient quand on tourne.
    #[test]
    fn texel_size_survives_a_rotation_of_the_camera() {
        let reference = Cascades::fit(&test_camera(), sun(), 1024, None);
        for (yaw, pitch) in [(0.0, 0.0), (2.4, 0.9), (-1.1, -1.2)] {
            let mut camera = test_camera();
            camera.yaw = yaw;
            camera.pitch = pitch;
            let turned = Cascades::fit(&camera, sun(), 1024, None);
            for index in 0..CASCADES {
                assert!(
                    (turned.slices[index].texel - reference.slices[index].texel).abs() < 1e-4,
                    "cascade {index} : le texel change avec l'orientation"
                );
            }
        }
    }

    /// L'ancrage : avancer d'une fraction de texel ne doit pas décaler la carte d'une fraction
    /// de texel, sinon tous les contours grouillent. Le centre ne bouge que par sauts entiers.
    #[test]
    fn the_map_only_moves_by_whole_texels() {
        let camera = test_camera();
        let reference = Cascades::fit(&camera, sun(), 1024, None);
        let texel = reference.slices[0].texel;

        for step in [0.1, 0.37, 0.9, 3.4] {
            let mut moved = test_camera();
            moved.position[0] += texel * step;
            let shifted = Cascades::fit(&moved, sun(), 1024, None);
            let offset = shifted.slices[0].min[0] - reference.slices[0].min[0];
            let remainder = (offset / texel).fract().abs();
            assert!(
                remainder < 1e-3 || (1.0 - remainder) < 1e-3,
                "le décalage {offset} n'est pas un multiple du texel {texel}"
            );
        }
    }

    #[test]
    fn moving_the_eye_keeps_the_grass_shadow_checkerboard() {
        let fit = |y| {
            let camera = Camera::spawn([0.0, y, 0.0], 16.0 / 9.0, 100_000.0);
            Cascades::fit(&camera, [0.6, 0.0, 0.8], 1024, None)
        };
        // Franchir une ligne de la grille sans bouger la touffe ni le soleil.
        let (before, after) = (fit(-0.1), fit(0.1));
        for i in 0..CLOSE {
            let slice = &before.slices[i];
            let blade = [0.9 * slice.split, 0.4 * slice.texel, 0.0];
            let square = |map: &Cascade| {
                let [u, v, _] = project(&map.texture_matrix, blade);
                ((u * 1024.0) as u32 + (v * 1024.0) as u32) & 1
            };
            assert_eq!(square(slice), square(&after.slices[i]), "cascade {i}");
        }
    }

    /// Un objet posé au-dessus de la tranche, du côté du soleil, doit être retenu : c'est lui qui
    /// projettera l'ombre, alors même qu'il est hors du champ de vue.
    #[test]
    fn a_caster_outside_the_view_is_still_collected() {
        let camera = test_camera();
        let cascades = Cascades::fit(&camera, sun(), 1024, None);
        let forward = camera.forward();
        // Un point au milieu de la première tranche, puis la tour qui le surplombe.
        let ground: [f32; 3] =
            std::array::from_fn(|a| camera.position[a] + forward[a] * (split_at(1, DISTANCE) * 0.5));
        let tower: [f32; 3] = std::array::from_fn(|a| ground[a] + sun()[a] * 3000.0);

        let cascade = &cascades.slices[0];
        assert!(cascade.accepts(cascades.to_light(ground), 400.0), "le sol visé doit être retenu");
        assert!(
            cascade.accepts(cascades.to_light(tower), 400.0),
            "le projeteur hors champ doit être retenu"
        );
    }

    /// Ce qui est du mauvais côté de la lumière, lui, ne projette rien dans cette tranche.
    #[test]
    fn what_lies_beyond_the_slice_is_dropped() {
        let camera = test_camera();
        let cascades = Cascades::fit(&camera, sun(), 1024, None);
        let forward = camera.forward();
        let ground: [f32; 3] =
            std::array::from_fn(|a| camera.position[a] + forward[a] * (split_at(1, DISTANCE) * 0.5));
        // Très loin sous la tranche, à l'opposé de l'astre.
        let below: [f32; 3] = std::array::from_fn(|a| ground[a] - sun()[a] * 200_000.0);
        assert!(!cascades.slices[0].accepts(cascades.to_light(below), 400.0));
    }

    /// Les cailloux sortent des cascades lointaines : leur ombre y tiendrait dans un texel, donc
    /// elle apparaîtrait et disparaîtrait au gré de l'ancrage.
    #[test]
    fn pebbles_drop_out_of_the_distant_cascades() {
        let cascades = Cascades::fit(&test_camera(), sun(), 2048, None);
        let close = &cascades.slices[0];
        let distant = &cascades.slices[CLOSE - 1];
        assert!(close.min_caster < distant.min_caster);

        // Une touffe d'herbe d'une vingtaine d'unités de rayon.
        assert!(20.0 > close.min_caster, "elle doit compter dans la première cascade");
        assert!(20.0 < distant.min_caster, "et sortir de la dernière");
    }

    #[test]
    fn ground_batches_share_their_lod_but_not_their_shadow_bounds() {
        let camera = Camera::spawn([0.0; 3], 16.0 / 9.0, 100_000.0);
        let cascades = Cascades::fit(&camera, [0.0, 0.0, 1.0], 2048, None);
        let far = &cascades.slices[FAR];
        // Un bloc de quatre cellules de côté chevauche le bord de la carte.
        let cell = crate::formats::esm::CELL_SIZE;
        let center = cascades.to_light([14.0 * cell, 2.0 * cell, 0.0]);
        assert!(far.accepts(center, 2.0 * cell * 2.0_f32.sqrt()));
        let tile = |x: f32| [[x * cell, 0.0, 0.0], [(x + 1.0) * cell, cell, 0.0]];
        assert!(far.overlaps_ground(tile(12.0)));
        assert!(far.overlaps_ground(tile(13.0)));
        assert!(!far.overlaps_ground(tile(15.0)));
        // Les quatre coins hors du cadre ne suffisent pas à écarter un lot.
        let slab = [[-2.0 * cell, -2.0 * cell, 0.0], [2.0 * cell, 2.0 * cell, 0.0]];
        assert!(cascades.slices[0].overlaps_ground(slab));
    }

    /// La carte du lointain ne se refait ni quand on tourne la tête, ni au fil des pas.
    #[test]
    fn the_far_map_is_kept_until_the_place_or_the_light_changes() {
        let camera = test_camera();
        let far = Cascades::fit(&camera, sun(), 2048, None).far_anew.expect("aucune carte encore");
        let mut turned = test_camera();
        turned.yaw = 2.9;
        turned.position[0] += FAR_STEP * 0.9;
        let kept = Cascades::fit(&turned, sun(), 2048, Some(&far));
        assert!(kept.far_anew.is_none());
        assert_eq!(kept.slices[FAR].texture_matrix, far.cascade.texture_matrix);
        // Tout ce qu'elle doit ombrer y tombe encore, de quelque côté qu'on regarde.
        for angle in 0..16 {
            let (s, c) = (angle as f32 * 0.3927).sin_cos();
            let at = [turned.position[0] + c * FAR_DISTANCE, turned.position[1] + s * FAR_DISTANCE, turned.position[2]];
            let t = project(&kept.slices[FAR].texture_matrix, at);
            assert!(t.iter().all(|v| (0.0..=1.0).contains(v)), "{angle} : {t:?}");
        }
        turned.position[0] += FAR_STEP * 0.2;
        assert!(Cascades::fit(&turned, sun(), 2048, Some(&far)).far_anew.is_some());
        let later = vec3_normalize([0.46, 0.35, 0.82]);
        assert!(Cascades::fit(&camera, later, 2048, Some(&far)).far_anew.is_some());
    }

    #[test]
    fn the_far_map_counts_steps_from_its_last_drawing_on_the_way_back_too() {
        let mut eye = test_camera();
        let start = eye.position[0];
        let mut kept = None;
        // Une demi-cellule à la fois, puis demi-tour. Seul un vrai dessin
        // change l'origine depuis laquelle on compte les pas.
        for (at, redraw) in [(0, true), (1, false), (2, true), (1, false), (0, true), (0, false)] {
            eye.position[0] = start + at as f32 * FAR_STEP * 0.5;
            let frame = Cascades::fit(&eye, sun(), 2048, kept.as_ref());
            assert_eq!(frame.far_anew.is_some(), redraw);
            if let Some(new) = frame.far_anew {
                kept = Some(new);
            }
            assert_eq!(frame.slices[FAR].texture_matrix, kept.as_ref().unwrap().cascade.texture_matrix);
        }
    }

    /// L'astre au zénith est le cas dégénéré du repère : la verticale du monde ne peut plus
    /// servir de référence. La base doit rester orthonormée quand même.
    #[test]
    fn the_light_frame_survives_a_zenith_sun() {
        for direction in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [0.4, 0.1, 0.9]] {
            let basis = light_basis(direction);
            for axis in 0..3 {
                let length = vec3_dot(basis[axis], basis[axis]).sqrt();
                assert!((length - 1.0).abs() < 1e-5, "l'axe {axis} doit être unitaire");
            }
            for (a, b) in [(0, 1), (1, 2), (0, 2)] {
                assert!(
                    vec3_dot(basis[a], basis[b]).abs() < 1e-5,
                    "les axes {a} et {b} doivent être orthogonaux"
                );
            }
        }
    }

    /// Les ombres s'éteignent quand l'astre rase l'horizon, et sont pleines dès qu'il monte.
    #[test]
    fn shadows_fade_out_when_the_light_grazes_the_horizon() {
        assert_eq!(strength(-0.2), 0.0);
        assert_eq!(strength(0.0), 0.0);
        assert!(strength(0.09) > 0.0 && strength(0.09) < 1.0);
        assert_eq!(strength(0.5), 1.0);
    }
}
