//! Le plan de marche seul ne connaît pas un battant qu'un script ouvre ou ferme.
use super::*;
use crate::formats::esm::{NavMesh, NavTriangle};

fn floor() -> Navigation {
    Navigation::build(&[&NavMesh {
        vertices: vec![[-800., -800., 0.], [800., -800., 0.], [800., 800., 0.], [-800., 800., 0.]],
        triangles: vec![
            NavTriangle { corners: [0, 1, 2], neighbours: [-1, -1, 1] },
            NavTriangle { corners: [0, 2, 3], neighbours: [0, -1, -1] },
        ],
        ..Default::default()
    }])
}

fn panel(y: f32) -> CollisionWorld {
    let mut world = CollisionWorld::default();
    let vertices = [[-500., y, 0.], [500., y, 0.], [500., y, 200.], [-500., y, 200.]];
    let shape = world.add_shape(&vertices, &[[0, 1, 2], [0, 2, 3]]).unwrap();
    world.place(shape, [0.; 3], [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], 1.);
    world
}

fn walker() -> Crowd {
    let mut actor = Person::new([0.; 3], 0., 1., 0, 1);
    actor.reference = 7;
    Crowd::new(vec![actor])
}

#[test]
fn a_closed_door_stops_the_body_and_feet_then_lets_them_through() {
    for nav in [floor(), Navigation::build(&[])] {
        let mut solid = panel(100.);
        let mut crowd = walker();
        crowd.hunt(7, Some([0., 400., 0.]), 200.);
        for _ in 0..180 {
            crowd.stir_in(&nav, &solid, [0.; 3], 12., 80., 1. / 60.);
        }
        let person = &crowd.people[0];
        assert!((80.0..83.0).contains(&person.position[1]), "porte fermée, position {:?}", person.position);
        assert!(!person.is_walking(), "sur place, allure {}", person.speed);
        solid.set_present(0, false);
        for _ in 0..180 {
            crowd.stir_in(&nav, &solid, [0.; 3], 12., 80., 1. / 60.);
        }
        assert!(crowd.people[0].position[1] > 370.);
    }
}

#[test]
fn a_long_combat_step_cannot_tunnel_through_a_thin_wall() {
    let mut crowd = walker();
    crowd.hunt(7, Some([0., 400., 0.]), 650.);
    crowd.people[0].speed = 650.;
    crowd.stir_in(&floor(), &panel(30.), [0.; 3], 12., 80., 0.1);
    assert!((11.0..13.0).contains(&crowd.people[0].position[1]), "{:?}", crowd.people[0].position);
}

#[test]
fn a_sidestep_slides_along_the_wall_on_the_same_floor() {
    let (mut crowd, nav, solid) = (walker(), floor(), panel(100.));
    for _ in 0..120 {
        crowd.sidle(7, [300., 300., 0.], [0., 600., 0.], 160.);
        crowd.stir_in(&nav, &solid, [0.; 3], 12., 80., 1. / 60.);
    }
    let [x, y, z] = crowd.people[0].position;
    assert!(x > 120. && (80.0..83.0).contains(&y) && z == 0., "{x} {y} {z}");
}

#[test]
fn pushing_a_bystander_does_not_push_them_through_a_wall() {
    let (mut crowd, nav, solid) = (walker(), floor(), panel(30.));
    let mut player = [0., -40., 0.];
    for _ in 0..110 {
        player = crowd.hold_off(&nav, &solid, player, [0., player[1] + 2., 0.], 1. / 60.);
    }
    let y = crowd.people[0].position[1];
    assert!((11.0..13.0).contains(&y), "{y}");
}

#[test]
fn a_scripted_overlap_can_only_shrink_and_does_not_launch_the_actor() {
    let (mut crowd, nav, solid) = (walker(), floor(), panel(10.));
    for y in [1., 12., -1.] {
        crowd.people[0].position[1] = y;
        crowd.stop_at_wall(&nav, &solid, 0, [0.; 3], None, 0.02);
        assert!((crowd.people[0].position[1] - y.min(0.)).abs() < 0.001);
    }
}

#[test]
fn a_moving_door_releases_walkers_of_different_sizes_at_any_frame_rate() {
    for (scale, hz) in [(0.6, 30), (1.0, 60), (1.4, 144)] {
        let (mut crowd, nav, mut solid) = (walker(), floor(), panel(100.));
        crowd.people[0].scale = scale;
        crowd.hunt(7, Some([0., 400., 0.]), 210.);
        let mut advance = |world: &CollisionWorld| {
            for _ in 0..2 * hz {
                crowd.stir_in(&nav, world, [0.; 3], 12., 80., 1. / hz as f32);
            }
            crowd.people[0].position[1]
        };
        let stop = advance(&solid);
        assert!((stop + 17.6 * scale - 100.).abs() < 0.1, "{scale} à {hz} Hz, y={stop}");
        solid.shift(0, [700., 0., 0.], [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
        assert!(advance(&solid) > 370.);
    }
}
