//! Fond de la carte locale, calculé à son ouverture. Le XML garde la charge du cadrage,
//! du curseur, de la légende et des repères. Ici on ne dessine que le sol.

use super::{CELL_SIZE, Chart, EsmContents, Spot};
use crate::formats::esm::NavMesh;
use crate::game::terrain::HeightField;

pub const KEY: &str = r"textures\interface\rengine_local.dds";
pub const SIDE: u32 = 512;
const N: usize = SIDE as usize;

struct Area {
    west: f32,
    north: f32,
    span: f32,
}

impl Area {
    /// La cellule courante et ses huit voisines. Au sud et à l'ouest le quotient est
    /// négatif et sa partie entière serait celle de la cellule d'à côté.
    fn outside([x, y, _]: [f32; 3]) -> Self {
        Self {
            west: ((x / CELL_SIZE).floor() - 1.) * CELL_SIZE,
            north: ((y / CELL_SIZE).floor() + 2.) * CELL_SIZE,
            span: CELL_SIZE * 3.,
        }
    }

    fn inside(feet: [f32; 3], points: impl Iterator<Item = [f32; 3]>) -> Self {
        let (mut lo, mut hi) = (feet, feet);
        for p in points.filter(|p| p.iter().all(|v| v.is_finite())) {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let span = (hi[0] - lo[0]).max(hi[1] - lo[1]) + 384.;
        Self { west: (lo[0] + hi[0] - span) * 0.5, north: (lo[1] + hi[1] + span) * 0.5, span }
    }

    fn project(&self, [x, y, _]: [f32; 3]) -> [f32; 2] {
        [(x - self.west) / self.span, (self.north - y) / self.span]
    }
}

pub fn survey(
    esm: &EsmContents,
    world: &str,
    heights: &HeightField,
    here: u32,
    visible: impl Fn(u32) -> bool,
    feet: [f32; 3],
    goals: &[[f32; 3]],
) -> (Chart, Vec<u8>) {
    let world = esm.worldspace_by_editor_id(world).map(|w| w.form_id);
    let room = esm.interiors.get(&here);
    // Freeside et les mondes des extensions sont montés comme des pièces,
    // mais restent des extérieurs. Leur numéro est celui du monde.
    let outside = here == 0 || room.is_some_and(|r| r.open);
    let terrain = if here == 0 { world } else { Some(here) };
    let title = match room {
        Some(r) => r.name.as_str(),
        None => world.and_then(|id| esm.names.get(&id)).map_or("", String::as_str),
    };
    let current = Area::outside(feet);
    let meshes: Vec<_> = esm
        .nav_meshes
        .iter()
        .filter(|m| {
            if !outside {
                return m.worldspace == 0 && m.cell == here;
            }
            Some(m.worldspace) == terrain
                && m.grid.is_none_or(|(x, y)| {
                    let [u, v] =
                        current.project([(x as f32 + 0.5) * CELL_SIZE, (y as f32 + 0.5) * CELL_SIZE, 0.]);
                    (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v)
                })
        })
        .collect();
    let refs = room.map_or(&esm.references, |r| &r.references);
    let doors: Vec<_> = refs
        .iter()
        .filter_map(|r| {
            let exit = r.teleport?;
            if !r.position.iter().all(|v| v.is_finite()) {
                return None;
            }
            if outside {
                if Some(r.worldspace) != terrain
                    || current.project(r.position).iter().any(|p| !(0.0..=1.0).contains(p))
                {
                    return None;
                }
            } else if room.is_none() {
                return None;
            }
            // Le parent d'une porte ou un script peut avoir changé son état.
            if !visible(r.form_id) {
                return None;
            }
            let id = *esm.door_cells.get(&exit.door)?;
            let name = esm
                .interiors
                .get(&id)
                .map(|c| c.name.as_str())
                .or_else(|| esm.names.get(&id).map(String::as_str))
                .or_else(|| world.and_then(|w| esm.names.get(&w)).map(String::as_str))
                .filter(|s| !s.is_empty())
                .or_else(|| esm.name_of(r))?;
            Some((name, r.position))
        })
        .collect();
    let area = if outside {
        current
    } else {
        let points = meshes.iter().flat_map(|m| m.vertices.iter().copied());
        Area::inside(feet, points.chain(doors.iter().map(|d| d.1)))
    };
    let spot = |&(name, p): &(&str, [f32; 3])| Spot {
        name: name.to_string(),
        at: area.project(p),
        form: 0,
        icon: r"Interface\Worldmap\waypoint_node.dds",
    };
    let mut places: Vec<_> = doors.iter().map(spot).collect();
    places.sort_by(|a, b| a.name.cmp(&b.name));
    // À un seuil, centrer une petite pièce sur le joueur en couperait la moitié.
    // Une grande zone garde une échelle lisible, avec le joueur au centre.
    let overview = !outside && area.span <= CELL_SIZE;
    let chart = Chart {
        image: KEY.into(),
        size: [if overview { 490. } else { 1024. }; 2],
        title: title.into(),
        player: area.project(feet),
        angle: 0.,
        places,
        goals: goals.iter().map(|&at| area.project(at)).collect(),
        destination: None,
        zoom: 1.,
        center: overview.then_some([0.5, 0.5]),
        dragging: false,
        pointed: None,
        goal: None,
    };
    let mut floor = vec![0u8; N * N];
    for mesh in meshes {
        trace(&area, mesh, (!outside).then_some(feet[2]), &mut floor);
    }
    let rgba = shade(&area, (outside && !heights.is_empty()).then_some(heights), &floor);
    (chart, rgba)
}

/// Remplir les triangles du plan de marche. Si deux étages se superposent, le plus proche
/// des pieds domine. Aucun sommet d'un maillage voisin ne doit agrandir la carte.
fn trace(area: &Area, mesh: &NavMesh, level: Option<f32>, floor: &mut [u8]) {
    let edge =
        |a: [f32; 2], b: [f32; 2], p: [f32; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    for triangle in &mesh.triangles {
        let points = triangle.corners.map(|i| mesh.vertices[i as usize]);
        if !points.iter().flatten().all(|v| v.is_finite()) {
            continue;
        }
        let [a, b, c] = points.map(|p| area.project(p).map(|v| v * N as f32));
        let cross = edge(a, b, c);
        if !cross.is_finite() || cross == 0. {
            continue;
        }
        let range = |i: usize| {
            let min = a[i].min(b[i]).min(c[i]).floor() as usize;
            let max = a[i].max(b[i]).max(c[i]).ceil() as usize;
            min..max.min(N)
        };
        let value = level.map_or(100, |z| {
            let elevation = points.iter().map(|p| p[2]).sum::<f32>() / 3.;
            (145. - (elevation - z).abs() * 0.35).max(45.) as u8
        });
        let sign = cross.signum();
        for y in range(1) {
            for x in range(0) {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                if sign * edge(a, b, p) >= 0. && sign * edge(b, c, p) >= 0. && sign * edge(c, a, p) >= 0. {
                    let cell = &mut floor[y * N + x];
                    *cell = (*cell).max(value);
                }
            }
        }
    }
}

/// Ombrer le relief chargé et marquer la limite des surfaces praticables. Faire le contour
/// après remplissage évite de tracer les diagonales et les jointures des cellules.
fn shade(area: &Area, heights: Option<&HeightField>, floor: &[u8]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(N * N * 4);
    let step = area.span / N as f32;
    let mut north = [f32::NAN; N];
    for y in 0..N {
        let mut west = f32::NAN;
        for (x, above) in north.iter_mut().enumerate() {
            let i = y * N + x;
            let mut intensity = floor[i];
            if let Some(z) = heights.and_then(|h| {
                h.height_at(area.west + (x as f32 + 0.5) * step, area.north - (y as f32 + 0.5) * step)
            }) {
                let slope = (z - west + z - *above) / step;
                let light = if slope.is_finite() { (slope * 55.).clamp(-42., 42.) } else { 0. };
                let contour =
                    [west, *above].iter().any(|v| v.is_finite() && (z / 256.).floor() != (v / 256.).floor());
                intensity = (52. + light + floor[i] as f32 * 0.65) as u8;
                if contour {
                    intensity = intensity.saturating_add(45);
                }
                west = z;
                *above = z;
            } else {
                west = f32::NAN;
                *above = f32::NAN;
            }
            if (x > 0 && (floor[i - 1] == 0) != (floor[i] == 0))
                || (y > 0 && (floor[i - N] == 0) != (floor[i] == 0))
            {
                intensity = 225;
            }
            pixels.extend_from_slice(&[intensity, intensity, intensity, 255]);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::esm::{self, Interior, NavTriangle};

    #[test]
    fn local_area_crosses_zero_and_points_north() {
        let area = Area::outside([-1., 0., 0.]);
        assert_eq!([area.west, area.north], [-8192., 8192.]);
        assert_eq!(area.project([-2048., 2048., 1.]), [0.5, 0.5]);
        assert_eq!(area.project([-8192., 8192., 2.]), [0., 0.]);
        let mut heights = HeightField::default();
        heights.insert((-1, 0), &[[42.; esm::LAND_GRID]; esm::LAND_GRID]);
        let pixels = shade(&area, Some(&heights), &vec![0; N * N]);
        assert_eq!(pixels.len(), N * N * 4);
        assert_eq!(&pixels[0..4], &[0, 0, 0, 255]);
        assert!(pixels[(N * N / 2 + N / 2) * 4] > 0);
    }

    #[test]
    fn another_exterior_shows_its_terrain_and_only_nearby_doors() {
        let mut esm = EsmContents::default();
        let door = |form_id, x| esm::Reference {
            form_id,
            worldspace: 21,
            position: [x, 2048., 0.],
            teleport: Some(esm::Teleport { door: 3, position: [0.; 3], rotation: [0.; 3] }),
            ..Default::default()
        };
        let references = vec![door(5, 1024.), door(6, 8. * CELL_SIZE)];
        esm.interiors.insert(21, Interior { open: true, references, ..Default::default() });
        esm.interiors.insert(22, Interior { name: "Cour".into(), ..Default::default() });
        esm.door_cells.insert(3, 22);
        let mut heights = HeightField::default();
        heights.insert((-1, 0), &[[42.; esm::LAND_GRID]; esm::LAND_GRID]);
        let feet = [-2048., 2048., 0.];
        let (chart, pixels) = survey(&esm, "", &heights, 21, |_| true, feet, &[]);
        assert_eq!(chart.places.len(), 1);
        assert_eq!(chart.places[0].at, [0.75, 0.5]);
        assert_eq!(chart.player, [0.5, 0.5]);
        assert!(pixels[(N * N / 2 + N / 2) * 4] > 0);
    }

    #[test]
    fn the_room_on_the_other_side_of_the_door_never_bleeds_through() {
        let mut esm = EsmContents::default();
        esm.interiors.insert(1, Interior::default());
        esm.interiors.insert(2, Interior::default());
        esm.nav_meshes.push(NavMesh {
            cell: 1,
            vertices: vec![[-100., -100., 0.], [0., 100., 0.], [100., -100., 0.]],
            triangles: vec![NavTriangle { corners: [0, 1, 2], ..Default::default() }],
            ..Default::default()
        });
        let room = |cell| survey(&esm, "", &HeightField::default(), cell, |_| true, [0.; 3], &[[0.; 3]]);
        let (chart, floor) = room(1);
        assert_eq!([chart.player, chart.goals[0]], [[0.5, 0.5]; 2]);
        assert_eq!(chart.center, Some([0.5, 0.5]));
        assert!(floor[(N * N / 2 + N / 2) * 4] > 0);
        assert!(room(2).1.as_chunks::<4>().0.iter().all(|pixel| pixel[0] == 0));
    }

    #[test]
    fn local_doors_follow_their_current_state() {
        let mut esm = EsmContents::default();
        esm.interiors.insert(1, Interior::default());
        esm.interiors.insert(2, Interior { name: "Cour".into(), ..Default::default() });
        esm.door_cells.insert(3, 2);
        let gate = esm::Reference {
            form_id: 4,
            initially_disabled: true,
            teleport: Some(esm::Teleport { door: 3, position: [0.; 3], rotation: [0.; 3] }),
            ..Default::default()
        };
        esm.interiors.get_mut(&1).unwrap().references.push(gate);
        // Le parent commande la porte, même avant le montage de sa cellule.
        use crate::game::script::Machine;
        esm.stage = std::sync::Arc::new(esm::stage::Stage::sample(&[4, 5], &[(5, 4, false)]));
        let mut machine = Machine::load(&esm);
        let heights = HeightField::default();
        let visible = |m: &Machine| {
            let (chart, _) = survey(&esm, "", &heights, 1, |id| m.is_present(id), [0.; 3], &[]);
            chart.places.len()
        };
        assert_eq!(visible(&machine), 0);
        machine.show(5, true);
        assert_eq!(visible(&machine), 1);
        machine.register_object(4, false);
        assert_eq!(visible(&machine), 1, "la cellule chargée tardivement garde cet état");
        machine.show(5, false);
        assert_eq!(visible(&machine), 0);
    }

    #[test]
    #[ignore = "lit les maillages de navigation et les portes du jeu dans FNV_DATA"]
    fn installed_local_map() {
        let data = std::env::var_os("FNV_DATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(crate::vfs::default_data_path);
        let esm = esm::load_groups(&data.join(crate::DEFAULT_ESM), Some(&[b"CELL", b"WRLD"])).unwrap();
        let (&cell, room) =
            esm.interiors.iter().find(|(_, r)| r.editor_id.eq_ignore_ascii_case("GSDocMitchellHouse")).unwrap();
        let door = room.references.iter().find(|r| r.teleport.is_some()).unwrap();
        let draw = |hidden| {
            survey(&esm, "WastelandNV", &HeightField::default(), cell, |id| Some(id) != hidden, door.position, &[])
        };
        let (chart, pixels) = draw(None);
        assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[0] > 0));
        assert!(chart.places.iter().any(|spot| spot.at == chart.player));
        assert_eq!(chart.center, Some([0.5, 0.5]));
        assert_ne!(chart.player, [0.5, 0.5]);
        let (without, _) = draw(Some(door.form_id));
        assert_eq!(chart.places.len(), without.places.len() + 1);
    }
}
