//! Où l'on a le droit de marcher, et par où passer pour aller d'un point à un autre.
//!
//! Le jeu livre ce plan tout fait : les `NAVM` du plugin sont des maillages triangulés dessinés à
//! la main dans l'éditeur, un par cellule, escaliers et passerelles compris. Ils portent la
//! hauteur du sol avec eux, ce qui les rend plus justes que le champ de hauteurs du terrain — qui
//! ignore tout ce qui est bâti — et infiniment moins chers à interroger que les coques de
//! collision, qu'il faudrait sonder par lancer de rayon.
//!
//! Deux choses manquent aux maillages bruts, et c'est le travail de ce module :
//!
//! - **le raccord entre cellules.** Chaque `NAVM` ne connaît ses voisins qu'à l'intérieur de
//!   lui-même ; au bord, il s'arrête net. Or les sommets de bord des deux cellules coïncident,
//!   et c'est par là qu'on recoud le tout en une seule surface.
//! - **le chemin.** Le maillage dit où l'on peut être, pas comment y aller : il faut un A* sur
//!   les triangles, puis un lissage, sans quoi le personnage suit servilement le milieu de chaque
//!   arête et zigzague au lieu de couper droit.

use std::collections::HashMap;

use crate::formats::esm::{CELL_SIZE, NavMesh};

/// Nombre de triangles qu'un A* a le droit de visiter avant d'abandonner.
///
/// Un personnage qui demande un chemin d'un bout à l'autre de la Mojave le paierait en centaines
/// de milliers de triangles visités, pour un trajet que personne ne verrait. Les routes de
/// patrouille du jeu tiennent, elles, dans quelques dizaines de triangles — l'écart entre deux
/// marqueurs consécutifs est de 231 unités en médiane.
const SEARCH_BUDGET: usize = 6_000;

/// Pas de la quantification des sommets pour recoudre deux maillages par une arête commune.
const WELD: f32 = 8.0;

/// Tolérance pour dire qu'une arête est posée sur une frontière de cellule, en unités.
const ON_BORDER: f32 = 1.0;

/// Écart de hauteur maximal entre deux bords qu'on accepte de raccorder, en unités.
///
/// Deux cellules voisines peuvent se toucher par le haut d'une falaise et le bas : leurs plans de
/// marche sont alors superposés en vue de dessus mais séparés de plusieurs mètres, et les relier
/// ferait traverser le vide. Cent unités, c'est la hauteur d'une marche d'escalier généreuse.
const STEP_UP: f32 = 100.0;

/// Un triangle du plan de marche, rangs de sommets et voisinages exprimés dans le tout.
#[derive(Debug, Clone, Copy)]
struct Triangle {
    corners: [u32; 3],
    /// Voisin par l'arête `n`, celle qui va du sommet `n` au suivant. -1 s'il n'y en a pas.
    neighbours: [i32; 3],
}

/// Un passage d'un maillage à l'autre que les voisinages du fichier ne déclarent pas.
///
/// Il ne peut pas se ranger dans les trois cases de voisinage d'un triangle : d'un côté de la
/// frontière il peut y avoir une longue arête et de l'autre cinq courtes, et cette longue arête
/// mène donc à cinq triangles à la fois.
#[derive(Debug, Clone, Copy)]
struct Crossing {
    to: u32,
    /// La porte réellement franchissable : le recouvrement des deux bords, pas l'un ou l'autre.
    gate: [[f32; 3]; 2],
}

/// La surface praticable d'une zone, recousue en un seul tenant.
pub struct Navigation {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<Triangle>,
    /// Triangles dont le centre tombe dans chaque cellule : c'est l'index qui évite de parcourir
    /// six cent mille triangles pour savoir sur lequel on se tient.
    cells: HashMap<(i32, i32), Vec<u32>>,
    /// Passages entre maillages, par triangle de départ.
    crossings: HashMap<u32, Vec<Crossing>>,
    /// Arêtes exactement communes recousues, et passages ouverts par recouvrement de bord.
    welds: usize,
    passages: usize,
}

impl Navigation {
    /// Recoud les maillages d'une zone en une seule surface.
    pub fn build(meshes: &[&NavMesh]) -> Navigation {
        let mut nav = Navigation {
            vertices: Vec::with_capacity(meshes.iter().map(|m| m.vertices.len()).sum()),
            triangles: Vec::with_capacity(meshes.iter().map(|m| m.triangles.len()).sum()),
            cells: HashMap::new(),
            crossings: HashMap::new(),
            welds: 0,
            passages: 0,
        };

        for mesh in meshes {
            let vertex_base = nav.vertices.len() as u32;
            let triangle_base = nav.triangles.len() as i32;
            nav.vertices.extend_from_slice(&mesh.vertices);
            nav.triangles.extend(mesh.triangles.iter().map(|t| Triangle {
                corners: t.corners.map(|c| vertex_base + c as u32),
                neighbours: t.neighbours.map(|n| match n >= 0 {
                    true => triangle_base + n as i32,
                    false => -1,
                }),
            }));
        }

        nav.welds = nav.stitch_shared_edges();
        nav.passages = nav.stitch_cell_borders();
        nav.index();
        nav
    }

    /// Arêtes exactement communes qui ont été recousues.
    pub fn welds(&self) -> usize {
        self.welds
    }

    /// Passages ouverts d'un maillage à l'autre par recouvrement de bord de cellule.
    pub fn passages(&self) -> usize {
        self.passages
    }

    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// Recoud les maillages entre eux : c'est ce qui fait des cellules un seul monde.
    ///
    /// Le jeu ne le fait pas pour nous. Chaque `NAVM` ne déclare de voisinage qu'entre ses propres
    /// triangles ; au bord de sa cellule, il s'arrête net. Deux règles referment ces bords :
    ///
    /// 1. **L'arête commune.** Deux triangles qui citent exactement les mêmes deux sommets se
    ///    tiennent. Mesuré sur la Mojave : ça n'arrive que 117 fois. L'éditeur ne fait pas
    ///    coïncider les sommets d'une cellule à l'autre, donc cette règle seule ne suffit pas.
    /// 2. **Le bord de cellule partagé.** 6 652 arêtes libres sont posées exactement sur une
    ///    frontière de cellule. Deux d'entre elles, portées par la même droite, qui se recouvrent
    ///    et sont à la même hauteur, décrivent le même passage vu des deux côtés — même si leurs
    ///    extrémités ne coïncident pas.
    fn stitch_shared_edges(&mut self) -> usize {
        let mut open: HashMap<([i64; 3], [i64; 3]), (usize, usize)> = HashMap::new();
        let mut welded = 0;

        for triangle in 0..self.triangles.len() {
            for edge in 0..3 {
                if self.triangles[triangle].neighbours[edge] >= 0 {
                    continue;
                }
                let (a, b) = self.ends(triangle, edge);
                // La clé ne retient pas le sens de parcours : deux triangles qui se font face
                // décrivent la même arête en sens inverse.
                let (a, b) = (knot(a), knot(b));
                let key = match a <= b {
                    true => (a, b),
                    false => (b, a),
                };
                match open.remove(&key) {
                    Some((other, other_edge)) => {
                        self.triangles[triangle].neighbours[edge] = other as i32;
                        self.triangles[other].neighbours[other_edge] = triangle as i32;
                        welded += 1;
                    }
                    None => {
                        open.insert(key, (triangle, edge));
                    }
                }
            }
        }
        welded
    }

    /// Referme les bords de cellule : deux arêtes libres portées par la même frontière, qui se
    /// recouvrent et sont à la même hauteur, sont le même passage vu des deux côtés.
    fn stitch_cell_borders(&mut self) -> usize {
        /// Une arête libre posée sur une frontière : son triangle, son rang, son étendue le long
        /// de la frontière, et sa hauteur moyenne.
        struct Border {
            triangle: usize,
            edge: usize,
            from: f32,
            to: f32,
            height: f32,
        }

        // Clé : l'axe de la frontière (0 pour x constant, 1 pour y) et son numéro de cellule.
        let mut lines: HashMap<(u8, i32), Vec<Border>> = HashMap::new();
        for triangle in 0..self.triangles.len() {
            for edge in 0..3 {
                if self.triangles[triangle].neighbours[edge] >= 0 {
                    continue;
                }
                let (a, b) = self.ends(triangle, edge);
                // Une arête « sur la frontière » a ses deux bouts sur la même droite de la grille.
                for axis in 0..2usize {
                    let border = (a[axis] / CELL_SIZE).round();
                    if (a[axis] - border * CELL_SIZE).abs() > ON_BORDER
                        || (b[axis] - border * CELL_SIZE).abs() > ON_BORDER
                    {
                        continue;
                    }
                    let along = 1 - axis;
                    lines.entry((axis as u8, border as i32)).or_default().push(Border {
                        triangle,
                        edge,
                        from: a[along].min(b[along]),
                        to: a[along].max(b[along]),
                        height: (a[2] + b[2]) / 2.0,
                    });
                }
            }
        }

        let mut welded = 0;
        for ((axis, border), borders) in lines.iter_mut() {
            let (axis, along) = (*axis as usize, 1 - *axis as usize);
            borders.sort_by(|a, b| a.from.total_cmp(&b.from));
            for first in 0..borders.len() {
                for second in first + 1..borders.len() {
                    // Triées par début : dès que l'une commence après la fin de l'autre, aucune
                    // de celles qui suivent ne peut la recouvrir non plus.
                    if borders[second].from >= borders[first].to {
                        break;
                    }
                    let (here, there) = (&borders[first], &borders[second]);
                    if here.triangle == there.triangle {
                        continue;
                    }
                    // Deux plans de marche superposés en vue de dessus mais séparés en hauteur —
                    // le haut d'une falaise et son pied — ne communiquent pas.
                    if (here.height - there.height).abs() > STEP_UP {
                        continue;
                    }
                    // La porte, c'est le recouvrement des deux bords : le franchir ailleurs
                    // reviendrait à passer là où l'un des deux côtés n'a pas de sol.
                    let height = (here.height + there.height) / 2.0;
                    let mut gate = [[0.0f32; 3]; 2];
                    for (slot, span) in [here.from.max(there.from), here.to.min(there.to)].iter().enumerate() {
                        gate[slot][axis] = *border as f32 * CELL_SIZE;
                        gate[slot][along] = *span;
                        gate[slot][2] = height;
                    }

                    self.crossings.entry(here.triangle as u32).or_default().push(Crossing {
                        to: there.triangle as u32,
                        gate,
                    });
                    self.crossings.entry(there.triangle as u32).or_default().push(Crossing {
                        to: here.triangle as u32,
                        gate,
                    });
                    welded += 1;
                }
            }
        }
        welded
    }

    /// Tous les triangles où l'on peut passer depuis celui-ci : ses voisins déclarés, et les
    /// passages ouverts vers les maillages d'à côté.
    fn ways_out(&self, triangle: u32) -> impl Iterator<Item = u32> + '_ {
        let declared = self.triangles[triangle as usize]
            .neighbours
            .into_iter()
            .filter(|&n| n >= 0)
            .map(|n| n as u32);
        let crossed = self.crossings.get(&triangle).into_iter().flatten().map(|c| c.to);
        declared.chain(crossed)
    }

    /// La porte à franchir pour passer d'un triangle au suivant, en coordonnées monde.
    fn gate(&self, here: u32, next: u32) -> Option<[[f32; 3]; 2]> {
        if let Some(edge) =
            self.triangles[here as usize].neighbours.iter().position(|&n| n == next as i32)
        {
            let (a, b) = self.ends(here as usize, edge);
            return Some([a, b]);
        }
        self.crossings.get(&here)?.iter().find(|c| c.to == next).map(|c| c.gate)
    }

    /// Les deux bouts d'une arête, en coordonnées monde.
    fn ends(&self, triangle: usize, edge: usize) -> ([f32; 3], [f32; 3]) {
        let corners = self.triangles[triangle].corners;
        (
            self.vertices[corners[edge] as usize],
            self.vertices[corners[(edge + 1) % 3] as usize],
        )
    }

    /// Range les triangles par cellule, par leur centre.
    fn index(&mut self) {
        for (number, triangle) in self.triangles.iter().enumerate() {
            let middle = self.centre(triangle);
            let cell = (
                (middle[0] / CELL_SIZE).floor() as i32,
                (middle[1] / CELL_SIZE).floor() as i32,
            );
            self.cells.entry(cell).or_default().push(number as u32);
        }
    }

    fn centre(&self, triangle: &Triangle) -> [f32; 3] {
        let corners = triangle.corners.map(|c| self.vertices[c as usize]);
        std::array::from_fn(|a| (corners[0][a] + corners[1][a] + corners[2][a]) / 3.0)
    }

    /// Le triangle sous un point, à l'aplomb, ou `None` s'il n'y a pas de sol là.
    ///
    /// À l'aplomb d'un point, il peut y avoir plusieurs étages — une passerelle au-dessus d'une
    /// rue. On retient celui dont la hauteur est la plus proche de celle demandée, ce qui garde
    /// un personnage sur sa passerelle au lieu de le faire tomber dans la rue.
    pub fn locate(&self, point: [f32; 3]) -> Option<u32> {
        let cell = ((point[0] / CELL_SIZE).floor() as i32, (point[1] / CELL_SIZE).floor() as i32);
        let mut best: Option<(f32, u32)> = None;

        // Un triangle peut déborder sur la cellule d'à côté : on regarde donc aussi les huit
        // voisines, faute de quoi la couture entre deux cellules serait un trou.
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &number in self.cells.get(&(cell.0 + dx, cell.1 + dy)).into_iter().flatten() {
                    let Some(height) = self.height_in(number, point) else { continue };
                    let gap = (height - point[2]).abs();
                    if best.is_none_or(|(closest, _)| gap < closest) {
                        best = Some((gap, number));
                    }
                }
            }
        }
        best.map(|(_, number)| number)
    }

    /// Hauteur du sol au point donné, en restant sur le triangle où l'on est ou l'un de ses
    /// voisins immédiats.
    ///
    /// C'est la question que pose un personnage qui avance d'un pas : il sait sur quel triangle il
    /// était, et il ne peut pas en avoir traversé plus d'un. Y répondre sans repasser par l'index
    /// des cellules coûte trois tests au lieu de deux cents.
    pub fn step(&self, from: u32, point: [f32; 3]) -> Option<(u32, f32)> {
        if let Some(height) = self.height_in(from, point) {
            return Some((from, height));
        }
        if from as usize >= self.triangles.len() {
            return None;
        }
        for next in self.ways_out(from) {
            if let Some(height) = self.height_in(next, point) {
                return Some((next, height));
            }
            // Deux triangles peuvent se toucher par un coin trop mince pour qu'un pas y tienne :
            // on regarde donc aussi les voisins du voisin.
            for far in self.ways_out(next) {
                if far == from {
                    continue;
                }
                if let Some(height) = self.height_in(far, point) {
                    return Some((far, height));
                }
            }
        }
        self.round_corner(from, point)
    }

    /// Le même pas, fait au sommet d'un virage : le triangle d'après peut être à l'autre bout de l'éventail.
    /// Au coin du comptoir du motel de Novac, sept triangles se partagent le sommet et il faut en traverser
    /// quatre. On passe de l'un à l'autre par leurs côtés communs, donc sans changer d'étage.
    fn round_corner(&self, from: u32, point: [f32; 3]) -> Option<(u32, f32)> {
        let gap = |corner: &u32| {
            let at = self.vertices[*corner as usize];
            (at[0] - point[0]).hypot(at[1] - point[1])
        };
        let corner = self.triangles[from as usize].corners.into_iter().min_by(|a, b| gap(a).total_cmp(&gap(b)))?;
        let mut fan = vec![from];
        let mut rank = 0;
        while let Some(&triangle) = fan.get(rank) {
            rank += 1;
            if let Some(height) = self.height_in(triangle, point) {
                return Some((triangle, height));
            }
            for next in self.ways_out(triangle) {
                if self.triangles[next as usize].corners.contains(&corner) && !fan.contains(&next) {
                    fan.push(next);
                }
            }
        }
        None
    }

    /// Hauteur du sol dans ce triangle précis, ou `None` si le point tombe à côté.
    fn height_in(&self, triangle: u32, point: [f32; 3]) -> Option<f32> {
        let corners = self.triangles.get(triangle as usize)?.corners.map(|c| self.vertices[c as usize]);
        let (u, v, w) = barycentric(corners, [point[0], point[1]])?;
        Some(corners[0][2] * u + corners[1][2] * v + corners[2][2] * w)
    }

    /// Un chemin de `from` à `to`, en points à suivre — le premier étant déjà le premier virage.
    ///
    /// Renvoie `None` si l'un des deux bouts n'est pas sur le plan de marche, ou si la recherche
    /// épuise son budget : dans les deux cas l'appelant doit renoncer à ce trajet, pas s'y
    /// engager à l'aveugle.
    pub fn route(&self, from: [f32; 3], to: [f32; 3]) -> Option<Vec<[f32; 3]>> {
        let start = self.locate(from)?;
        let goal = self.locate(to)?;
        if start == goal {
            return Some(vec![to]);
        }

        let crossed = self.search(start, goal)?;
        let mut path = self.smooth(&crossed, from, to);
        // Recaler chaque point sur le sol le plus proche de sa hauteur dans le couloir.
        for point in path.iter_mut() {
            if let Some(triangle) = self.locate(*point) {
                if let Some(height) = self.height_in(triangle, *point) {
                    point[2] = height;
                }
            }
        }
        Some(path)
    }

    /// A* sur les triangles : la suite de triangles traversés, du départ à l'arrivée.
    fn search(&self, start: u32, goal: u32) -> Option<Vec<u32>> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;

        // Le coût d'un triangle est une distance en unités : on l'ordonne en entier pour que le
        // tas soit total, un flottant ne l'étant pas.
        let mut best: HashMap<u32, (f32, u32)> = HashMap::new();
        let mut queue: BinaryHeap<(Reverse<u32>, u32)> = BinaryHeap::new();
        let target = self.centre(&self.triangles[goal as usize]);

        best.insert(start, (0.0, start));
        queue.push((Reverse(0), start));
        let mut visited = 0usize;

        while let Some((_, triangle)) = queue.pop() {
            if triangle == goal {
                // On remonte les parents jusqu'au départ.
                let mut chain = vec![goal];
                while *chain.last()? != start {
                    chain.push(best.get(chain.last()?)?.1);
                }
                chain.reverse();
                return Some(chain);
            }
            visited += 1;
            if visited > SEARCH_BUDGET {
                return None;
            }

            let here = self.centre(&self.triangles[triangle as usize]);
            let spent = best.get(&triangle).map_or(f32::MAX, |&(cost, _)| cost);
            for next in self.ways_out(triangle).collect::<Vec<_>>() {
                let there = self.centre(&self.triangles[next as usize]);
                let cost = spent + distance(here, there);
                if best.get(&next).is_some_and(|&(known, _)| known <= cost) {
                    continue;
                }
                best.insert(next, (cost, triangle));
                queue.push((Reverse((cost + distance(there, target)) as u32), next));
            }
        }
        None
    }

    /// Les endroits qu'on rejoint depuis `from` en marchant au plus `span` unités, par des triangles que
    /// `open` accepte : le centre de chacun et la longueur du trajet, à vue de triangles.
    pub fn within(&self, from: [f32; 3], span: f32, open: impl Fn([f32; 3]) -> bool) -> Vec<(u32, [f32; 3], f32)> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;

        /// Deux mille unités autour de soi en comptent quelques centaines dans la plupart des lieux.
        const BUDGET: usize = 1_500;

        let Some(start) = self.locate(from) else { return Vec::new() };
        let mut best: HashMap<u32, f32> = HashMap::from([(start, 0.0)]);
        let mut queue = BinaryHeap::from([(Reverse(0u32), start)]);
        let mut found = Vec::new();
        let mut done = std::collections::HashSet::new();
        while let Some((_, triangle)) = queue.pop() {
            if !done.insert(triangle) {
                continue;
            }
            if done.len() > BUDGET {
                break;
            }
            let spent = best[&triangle];
            let here = if triangle == start { from } else { self.centre(&self.triangles[triangle as usize]) };
            if triangle != start {
                found.push((triangle, here, spent));
            }
            for next in self.ways_out(triangle).collect::<Vec<_>>() {
                let there = self.centre(&self.triangles[next as usize]);
                let cost = spent + distance(here, there);
                if cost > span || best.get(&next).is_some_and(|&known| known <= cost) || !open(there) {
                    continue;
                }
                best.insert(next, cost);
                queue.push((Reverse(cost as u32), next));
            }
        }
        found
    }

    /// Tire un fil tendu à travers la suite de triangles : l'algorithme de l'entonnoir.
    ///
    /// Sans lui, le chemin passe par le milieu de chaque arête traversée et le personnage zigzague
    /// d'un pas à l'autre au lieu de couper droit vers son but. L'entonnoir garde deux rayons, un
    /// à gauche et un à droite, les resserre à chaque porte franchie, et pose un virage exactement
    /// là où ils se croisent — c'est-à-dire là où un mur oblige vraiment à tourner.
    fn smooth(&self, crossed: &[u32], from: [f32; 3], to: [f32; 3]) -> Vec<[f32; 3]> {
        let flat = |p: [f32; 3]| [p[0], p[1]];
        // Le cône est plat, mais chaque porte garde sa hauteur. Avec un z nul, un virage
        // sur une passerelle retomberait dans la rue que l'on voit juste au-dessous.
        let mut gates = Vec::with_capacity(crossed.len() + 1);
        gates.push((from, from));

        for pair in crossed.windows(2) {
            let (here, next) = (pair[0], pair[1]);
            let Some(ends) = self.gate(here, next) else { continue };
            let (a, b) = (flat(ends[0]), flat(ends[1]));

            // Gauche et droite se décident par rapport au sens de la marche, et non par le sens
            // d'enroulement du triangle : c'est la seule façon d'être juste sans rien supposer de
            // la convention de l'éditeur.
            let heading = {
                let (here, next) = (self.centre(&self.triangles[here as usize]), self.centre(&self.triangles[next as usize]));
                [next[0] - here[0], next[1] - here[1]]
            };
            let middle = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            match cross(heading, [a[0] - middle[0], a[1] - middle[1]]) > 0.0 {
                true => gates.push((ends[0], ends[1])),
                false => gates.push((ends[1], ends[0])),
            }
        }
        gates.push((to, to));

        let mut path: Vec<[f32; 3]> = Vec::new();
        let (mut apex, mut left, mut right) = (flat(from), flat(from), flat(from));
        let (mut apex_at, mut left_at, mut right_at) = (0usize, 0usize, 0usize);
        let mut gate = 1;

        while gate < gates.len() {
            let (next_left, next_right) = (flat(gates[gate].0), flat(gates[gate].1));

            // Le rayon droit ne peut que se resserrer ; s'il dépasse le gauche, c'est que le
            // gauche touchait un mur : ce mur devient un virage, et l'entonnoir repart de là.
            if area(apex, right, next_right) >= 0.0 {
                // L'égalité compte comme « toujours dedans » : un rayon exactement aligné sur
                // l'autre bord ne l'a pas franchi. Sans cette tolérance, un départ posé pile sur
                // une arête — l'entonnoir est alors plat — pose un virage à chaque porte.
                if apex == right || area(apex, left, next_right) <= 0.0 {
                    right = next_right;
                    right_at = gate;
                } else {
                    path.push(gates[left_at].0);
                    apex = left;
                    apex_at = left_at;
                    left = apex;
                    right = apex;
                    left_at = apex_at;
                    right_at = apex_at;
                    gate = apex_at + 1;
                    continue;
                }
            }
            if area(apex, left, next_left) <= 0.0 {
                if apex == left || area(apex, right, next_left) >= 0.0 {
                    left = next_left;
                    left_at = gate;
                } else {
                    path.push(gates[right_at].1);
                    apex = right;
                    apex_at = right_at;
                    left = apex;
                    right = apex;
                    left_at = apex_at;
                    right_at = apex_at;
                    gate = apex_at + 1;
                    continue;
                }
            }
            gate += 1;
        }

        // L'arrivée est parfois déjà posée par l'entonnoir, quand la dernière porte l'a fait
        // sortir du cône : la reposer ferait un virage sur place, que le marcheur lit comme un
        // arrêt suivi d'un demi-tour.
        if path.last().is_none_or(|last| flat(*last) != flat(to)) {
            path.push(to);
        }
        path
    }

    /// Un point praticable tiré au hasard autour de `around`, dans un rayon donné.
    ///
    /// Sert au flâneur, qui n'a pas de but précis mais une aire où traîner. Le tirage est mêlé à
    /// une graine plutôt que pris à une source d'aléa : deux exécutions donnent alors la même
    /// scène, ce qui rend une capture d'écran comparable à la précédente.
    pub fn stroll(&self, around: [f32; 3], radius: f32, seed: u32) -> Option<[f32; 3]> {
        const TRIES: u32 = 6;

        for attempt in 0..TRIES {
            let draw = shuffle(seed.wrapping_add(attempt.wrapping_mul(0x9e37_79b9)));
            let angle = (draw >> 8) as f32 / (1u32 << 24) as f32 * std::f32::consts::TAU;
            // La racine répartit uniformément sur le disque : sans elle, tout le monde se serre
            // au milieu.
            let reach = radius * ((draw & 0xFF) as f32 / 255.0).sqrt();
            let point =
                [around[0] + angle.cos() * reach, around[1] + angle.sin() * reach, around[2]];
            if let Some(triangle) = self.locate(point) {
                if let Some(height) = self.height_in(triangle, point) {
                    return Some([point[0], point[1], height]);
                }
            }
        }
        None
    }
}

/// Quantifie un sommet pour reconnaître deux bords qui se touchent.
fn knot(vertex: [f32; 3]) -> [i64; 3] {
    vertex.map(|v| (v / WELD).round() as i64)
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn cross(u: [f32; 2], v: [f32; 2]) -> f32 {
    u[0] * v[1] - u[1] * v[0]
}

/// Deux fois l'aire orientée du triangle `abc`, vue du dessus. Positive si `c` est à gauche de
/// `ab`.
fn area(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    cross([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]])
}

/// Coordonnées barycentriques d'un point dans un triangle vu du dessus, ou `None` s'il est dehors.
///
/// La tolérance n'est pas cosmétique : un personnage qui marche pile sur une arête doit appartenir
/// à l'un des deux triangles, et l'arithmétique flottante ne garantit pas qu'il appartienne à
/// exactement un.
fn barycentric(corners: [[f32; 3]; 3], point: [f32; 2]) -> Option<(f32, f32, f32)> {
    const EDGE: f32 = -1e-4;

    let flat = corners.map(|c| [c[0], c[1]]);
    let total = area(flat[0], flat[1], flat[2]);
    if total.abs() < 1e-6 {
        return None;
    }
    let u = area(point, flat[1], flat[2]) / total;
    let v = area(flat[0], point, flat[2]) / total;
    let w = 1.0 - u - v;
    (u >= EDGE && v >= EDGE && w >= EDGE).then_some((u, v, w))
}

/// Brasse un entier de façon que chaque bit d'entrée touche chaque bit de sortie.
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
    use crate::formats::esm::NavTriangle;

    /// Une grille de `wide` x `tall` quads de `step` unités, chacun coupé en deux triangles,
    /// posée à plat à la hauteur `height`, coin bas-gauche à `origin`.
    ///
    /// Aucun voisinage n'est déclaré, pas même à l'intérieur de la grille : c'est la recouture qui
    /// doit tout retrouver, et l'éprouver ainsi la met vraiment à l'épreuve.
    fn slab(origin: [f32; 2], wide: usize, tall: usize, step: f32, height: f32) -> NavMesh {
        let line = wide + 1;
        let vertices = (0..line * (tall + 1))
            .map(|n| {
                let (x, y) = (n % line, n / line);
                [origin[0] + x as f32 * step, origin[1] + y as f32 * step, height]
            })
            .collect();

        let mut triangles = Vec::new();
        for y in 0..tall {
            for x in 0..wide {
                let corner = (y * line + x) as u16;
                let (right, up) = (corner + 1, corner + line as u16);
                triangles.push(NavTriangle { corners: [corner, right, up], neighbours: [-1; 3] });
                triangles.push(NavTriangle { corners: [right, up + 1, up], neighbours: [-1; 3] });
            }
        }
        NavMesh { cell: 0, worldspace: 1, grid: None, vertices, triangles }
    }

    fn square(origin: [f32; 2], side: usize, step: f32, height: f32) -> NavMesh {
        slab(origin, side, side, step, height)
    }

    /// Les maillages ne se citent pas d'une cellule à l'autre : sans recouture, un personnage
    /// buterait sur une frontière invisible tous les cent mètres.
    #[test]
    fn deux_dalles_voisines_se_recousent() {
        let west = square([0.0, 0.0], 2, 100.0, 10.0);
        let east = square([200.0, 0.0], 2, 100.0, 10.0);
        let nav = Navigation::build(&[&west, &east]);

        assert_eq!(nav.triangle_count(), 16);
        let seams = nav
            .triangles
            .iter()
            .flat_map(|t| t.neighbours)
            .filter(|&n| n >= 0)
            .count();
        // Chaque dalle a 8 triangles ; les voisinages internes viennent tous de la recouture,
        // le maillage d'origine n'en déclarant aucun.
        assert!(seams >= 22, "les deux dalles ne tiennent pas ensemble : {seams} voisinages");

        // Et le chemin traverse effectivement d'une dalle à l'autre.
        let path = nav.route([50.0, 50.0, 10.0], [350.0, 50.0, 10.0]).expect("un chemin existe");
        assert_eq!(path.last().copied(), Some([350.0, 50.0, 10.0]));
    }

    /// Le cas réel : l'éditeur ne fait pas coïncider les sommets d'une cellule à l'autre. D'un
    /// côté de la frontière un long bord, de l'autre deux courts — aucune arête n'est commune, et
    /// pourtant le passage existe. Sur la Mojave, l'arête exactement partagée n'arrive que 117
    /// fois : sans cette règle-là, chaque cellule serait une île.
    #[test]
    fn un_bord_de_cellule_se_referme_sans_sommet_commun() {
        let ouest = slab([0.0, 0.0], 1, 1, CELL_SIZE, 0.0);
        let est = slab([CELL_SIZE, 0.0], 1, 2, CELL_SIZE / 2.0, 0.0);

        let nav = Navigation::build(&[&ouest, &est]);
        assert_eq!(nav.passages(), 2, "le long bord ouvre sur les deux courts d'en face");

        let path = nav
            .route([1000.0, 2000.0, 0.0], [CELL_SIZE + 1000.0, 3000.0, 0.0])
            .expect("on passe d'une cellule à l'autre");
        assert_eq!(path.last().map(|p| [p[0], p[1]]), Some([CELL_SIZE + 1000.0, 3000.0]));
    }

    /// Deux cellules qui se touchent par le haut d'une falaise et son pied ont bien des bords
    /// superposés en vue de dessus — mais les relier ferait marcher dans le vide.
    #[test]
    fn une_falaise_entre_deux_cellules_ne_se_referme_pas() {
        let bas = slab([0.0, 0.0], 1, 1, CELL_SIZE, 0.0);
        let haut = slab([CELL_SIZE, 0.0], 1, 1, CELL_SIZE, 900.0);
        let nav = Navigation::build(&[&bas, &haut]);

        assert_eq!(nav.passages(), 0);
        assert!(nav.route([1000.0, 2000.0, 0.0], [CELL_SIZE + 1000.0, 2000.0, 900.0]).is_none());
    }

    #[test]
    fn le_sol_se_trouve_a_l_aplomb() {
        let nav = Navigation::build(&[&square([0.0, 0.0], 4, 100.0, 42.0)]);

        let triangle = nav.locate([150.0, 250.0, 40.0]).expect("le point est sur la dalle");
        assert_eq!(nav.height_in(triangle, [150.0, 250.0, 0.0]), Some(42.0));
        assert!(nav.locate([-500.0, 0.0, 42.0]).is_none(), "hors de la dalle, il n'y a rien");
    }

    /// À l'aplomb d'une passerelle, il y a deux sols. Celui qu'on retient est celui dont on est le
    /// plus proche, sans quoi un personnage tomberait dans la rue à chaque pas.
    #[test]
    fn deux_etages_se_departagent_par_la_hauteur() {
        let rue = square([0.0, 0.0], 2, 100.0, 0.0);
        let passerelle = square([0.0, 0.0], 2, 100.0, 300.0);
        let nav = Navigation::build(&[&rue, &passerelle]);

        let bas = nav.locate([50.0, 50.0, 10.0]).expect("la rue");
        let haut = nav.locate([50.0, 50.0, 290.0]).expect("la passerelle");
        assert_eq!(nav.height_in(bas, [50.0, 50.0, 0.0]), Some(0.0));
        assert_eq!(nav.height_in(haut, [50.0, 50.0, 0.0]), Some(300.0));
    }

    /// Un pas ordinaire ne quitte pas son triangle, ou passe à un voisin : y répondre sans
    /// repasser par l'index des cellules est ce qui rend la marche assez peu chère pour tourner
    /// à chaque image.
    #[test]
    fn un_pas_reste_dans_le_voisinage() {
        let nav = Navigation::build(&[&square([0.0, 0.0], 4, 100.0, 5.0)]);
        let start = nav.locate([50.0, 50.0, 5.0]).expect("le départ");

        let (next, height) = nav.step(start, [150.0, 50.0, 5.0]).expect("un pas de cent unités");
        assert_eq!(height, 5.0);
        assert_ne!(next, start, "il a changé de triangle");
        assert!(nav.step(start, [10_000.0, 0.0, 5.0]).is_none(), "un saut n'est pas un pas");
    }

    /// Le lissage, c'est tout l'intérêt du A* sur les triangles : sans lui le chemin passe par le
    /// milieu de chaque arête franchie et le personnage zigzague sur une ligne droite.
    #[test]
    fn un_chemin_droit_ne_fait_pas_de_detour() {
        let nav = Navigation::build(&[&slab([0.0, 0.0], 8, 1, 100.0, 0.0)]);
        let path = nav.route([50.0, 50.0, 0.0], [750.0, 50.0, 0.0]).expect("un chemin existe");

        assert_eq!(path.len(), 1, "une ligne droite n'a aucun virage : {path:?}");
        // Et sa longueur est bien celle du segment, pas celle d'un escalier.
        let walked: f32 = std::iter::once([50.0, 50.0, 0.0])
            .chain(path.iter().copied())
            .collect::<Vec<_>>()
            .windows(2)
            .map(|s| distance(s[0], s[1]))
            .sum();
        assert!((walked - 700.0).abs() < 1.0, "chemin de {walked} unités pour 700 en ligne droite");
    }

    /// Un couloir coudé : le chemin doit poser un virage au coin intérieur, et un seul.
    #[test]
    fn un_couloir_coude_pose_un_virage_au_coin() {
        // Une branche vers l'est, une branche vers le nord, qui se touchent par un carré.
        let est = slab([0.0, 0.0], 8, 1, 100.0, 0.0);
        let nord = slab([700.0, 100.0], 1, 6, 100.0, 0.0);
        let nav = Navigation::build(&[&est, &nord]);

        let path = nav.route([50.0, 50.0, 0.0], [750.0, 650.0, 0.0]).expect("un chemin existe");
        assert_eq!(path.len(), 2, "un coin, donc un virage et l'arrivée : {path:?}");
        // Et il est bien posé sur le coin intérieur, celui qu'il faut serrer.
        assert_eq!([path[0][0], path[0][1]], [700.0, 100.0]);
        assert_eq!(path[1], [750.0, 650.0, 0.0]);
    }

    #[test]
    fn un_virage_sur_la_passerelle_garde_la_hauteur_de_la_passerelle() {
        let rue = slab([0.0, 0.0], 8, 7, 100.0, 0.0);
        let est = slab([0.0, 0.0], 8, 1, 100.0, 288.0);
        let nord = slab([700.0, 100.0], 1, 6, 100.0, 288.0);
        let nav = Navigation::build(&[&rue, &est, &nord]);
        let path = nav.route([50.0, 50.0, 288.0], [750.0, 650.0, 288.0]).unwrap();
        assert_eq!(path, [[700.0, 100.0, 288.0], [750.0, 650.0, 288.0]]);
    }

    #[test]
    fn une_poursuite_ne_change_pas_d_etage_au_bord_du_maillage() {
        use crate::game::people::{Crowd, Person};
        let bas = slab([-100.0, -100.0], 2, 2, 100.0, 0.0);
        let haut = slab([-100.0, -100.0], 2, 6, 100.0, 288.0);
        let nav = Navigation::build(&[&bas, &haut]);
        let mut who = Person::new([0.; 3], 0., 1., 0, 1);
        who.reference = 7;
        let mut crowd = Crowd::new(vec![who]);
        crowd.hunt(7, Some([0., 400., 0.]), 210.);
        for _ in 0..120 {
            crowd.stir_in(&nav, &Default::default(), [0.; 3], 12., 85., 1. / 30.);
            let [_, _, z] = crowd.people()[0].position;
            assert!(z.abs() < 0.01, "un autre étage est à la verticale, z={z}");
        }
    }


    #[test]
    fn le_flaneur_reste_sur_le_plan_de_marche() {
        let nav = Navigation::build(&[&square([0.0, 0.0], 4, 100.0, 7.0)]);

        let mut seen = 0;
        for seed in 0..40u32 {
            let Some(point) = nav.stroll([200.0, 200.0, 7.0], 150.0, seed) else { continue };
            seen += 1;
            assert!((point[2] - 7.0).abs() < 1e-3, "il traîne au niveau du sol : {point:?}");
            assert!(nav.locate(point).is_some(), "et sur le plan de marche : {point:?}");
        }
        assert!(seen > 30, "seulement {seen} promenades sur 40 aboutissent");
    }

    /// Une recherche sans issue doit rendre la main, pas parcourir le monde entier.
    #[test]
    fn un_but_inaccessible_ne_coute_pas_le_monde() {
        let ici = square([0.0, 0.0], 4, 100.0, 0.0);
        let ailleurs = square([100_000.0, 0.0], 4, 100.0, 0.0);
        let nav = Navigation::build(&[&ici, &ailleurs]);

        assert!(nav.route([50.0, 50.0, 0.0], [100_050.0, 50.0, 0.0]).is_none());
    }
}
