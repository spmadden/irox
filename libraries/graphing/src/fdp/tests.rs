// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use super::*;
use crate::{Edge, EdgeDescriptor, Node};
use irox_geometry::Vector2D;
use irox_tools::identifier::Identifier;

fn id(name: &str) -> SharedNodeIdentifier {
    Identifier::from(name).into()
}

fn pair(vector: Vector<f64>, directed: bool, reversed: bool) -> Simulation {
    let mut graph = Graph::new();
    for name in ["a", "b"] {
        graph.add_node(Node::from_id(name.into()).into()).unwrap();
    }
    let descriptor = EdgeDescriptor(Identifier::from("ab").into());
    let (left, right) = if reversed {
        (id("b"), id("a"))
    } else {
        (id("a"), id("b"))
    };
    let edge = if directed {
        Edge::Directed {
            descriptor,
            from: left,
            to: right,
        }
    } else {
        Edge::Undirected {
            descriptor,
            left,
            right,
        }
    };
    graph.add_edge(edge.into()).unwrap();
    Simulation::new(
        SimulationParams::default(),
        Vec::new(),
        Rc::new(RefCell::new(graph)),
        Box::new(PairPlacement(vector)),
    )
}

struct PairPlacement(Vector<f64>);
impl InitialNodePlacer for PairPlacement {
    fn place_node(&mut self, _: &mut SharedNode, node: &mut SimulationWorkingNode) {
        if node.node == id("b") {
            node.current_position = self.0;
        }
    }
}

fn node<'a>(sim: &'a Simulation, name: &str) -> &'a SimulationWorkingNode {
    sim.working_nodes.get(&id(name)).unwrap()
}

fn separation(sim: &Simulation) -> Vector<f64> {
    node(sim, "b").current_position - node(sim, "a").current_position
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-10,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn spring_strength_scales_the_correction() {
    for (strength, expected) in [(Some(0.1), 3.5), (Some(0.0), 0.0), (None, 35.0)] {
        let mut sim = pair(Vector::new(100.0, 0.0), false, false);
        sim.iter_nodes(|_, _, _| {});
        EdgeForce::default()
            .with_fixed_strength(strength)
            .force(&mut sim, 1.0);
        close(node(&sim, "a").current_velocity.vx, expected);
        close(node(&sim, "b").current_velocity.vx, -expected);
    }
}

#[test]
fn spring_uses_degrees_for_both_default_strength_and_bias() {
    let mut sim = pair(Vector::new(90.0, 0.0), true, false);
    sim.node_mut(&id("a"), |n| n.num_edges = 4.0);
    sim.node_mut(&id("b"), |n| n.num_edges = 2.0);
    EdgeForce::default().force(&mut sim, 0.5);
    // 60 units of stretch, strength 1/2 and alpha 1/2, split 1:2.
    close(node(&sim, "a").current_velocity.vx, 5.0);
    close(node(&sim, "b").current_velocity.vx, -10.0);
}

#[test]
fn spring_resolves_subunit_lengths_without_a_distance_floor() {
    for (distance, expected) in [(0.5, 0.0), (0.25, -0.125), (1e-300, -0.25)] {
        let mut sim = pair(Vector::new(distance, 0.0), false, false);
        EdgeForce::default().with_distance(0.5).force(&mut sim, 1.0);
        close(node(&sim, "a").current_velocity.vx, expected);
        close(node(&sim, "b").current_velocity.vx, -expected);
    }
}

#[test]
fn coincident_spring_separates_reproducibly_in_either_order() {
    let run = |reverse| {
        let mut sim = pair(Vector::ZERO, false, reverse);
        EdgeForce::default().force(&mut sim, 1.0);
        let a = node(&sim, "a").current_velocity;
        let b = node(&sim, "b").current_velocity;
        close((b - a).magnitude(), 30.0);
        close((a + b).magnitude(), 0.0);
        a
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn spring_uses_predicted_separation_without_squaring_large_values() {
    let mut sim = pair(Vector::new(1e200, 0.0), false, false);
    sim.forces.push(Force::Edge(EdgeForce::default()));
    sim.tick();
    assert!(
        sim.params.average_energy.is_finite(),
        "overflow computing speed"
    );
    close(separation(&sim).vx / 1e200, 1.0 - 0.6 * sim.params.alpha);

    let mut sim = pair(Vector::new(28.0, 0.0), false, false);
    sim.node_mut(&id("b"), |n| n.current_velocity.vx = 2.0);
    EdgeForce::default().force(&mut sim, 1.0);
    close(node(&sim, "a").current_velocity.vx, 0.0);
    close(node(&sim, "b").current_velocity.vx, 2.0);
}

#[test]
fn spring_respects_a_pin_even_before_the_first_tick() {
    let mut sim = pair(Vector::new(40.0, 0.0), false, false);
    sim.node_mut(&id("a"), |n| {
        n.fixed_position = Some(Vector::new(10.0, 0.0).to_point());
        n.current_velocity.vx = 80.0;
    });
    sim.forces.push(Force::Edge(EdgeForce::default()));
    sim.tick();
    close(separation(&sim).vx, 30.0);
    close(node(&sim, "b").current_velocity.vx, 0.0);
}

#[test]
fn spring_bounds_stiff_corrections_and_skips_invalid_inputs() {
    for (k, distance, alpha, expected) in [
        (f64::MAX, 30.0, 1.0, 35.0),
        (f64::NAN, 30.0, 1.0, 0.0),
        (1.0, f64::INFINITY, 1.0, 0.0),
        (1.0, 30.0, f64::NAN, 0.0),
    ] {
        let mut sim = pair(Vector::new(100.0, 0.0), false, false);
        sim.iter_nodes(|_, _, _| {});
        EdgeForce::default()
            .with_distance(distance)
            .with_fixed_strength(Some(k))
            .with_iterations(4)
            .force(&mut sim, alpha);
        close(node(&sim, "a").current_velocity.vx, expected);
        close(node(&sim, "b").current_velocity.vx, -expected);
    }
    let mut sim = pair(Vector::new(f64::NAN, 0.0), false, false);
    EdgeForce::default().force(&mut sim, 1.0);
    assert_eq!(node(&sim, "a").current_velocity, Vector::ZERO);
}

#[test]
fn spring_rejects_both_impulses_if_one_position_would_overflow() {
    let mut sim = pair(Vector::new(1.75e308, 0.0), false, false);
    sim.node_mut(&id("a"), |n| n.current_position.vx = 1.7e308);
    sim.forces
        .push(Force::Edge(EdgeForce::default().with_distance(1e308)));
    sim.tick();
    for name in ["a", "b"] {
        assert!(node(&sim, name).current_position.vx.is_finite());
        assert_eq!(node(&sim, name).current_velocity, Vector::ZERO);
    }
}

#[test]
fn spring_preserves_the_axis_when_predicted_positions_coincide() {
    let mut sim = pair(Vector::new(30.0, 0.0), false, false);
    sim.node_mut(&id("b"), |n| n.current_velocity.vx = -30.0);
    EdgeForce::default().force(&mut sim, 1.0);
    assert_eq!(node(&sim, "a").current_velocity, Vector::new(-15.0, 0.0));
    assert_eq!(node(&sim, "b").current_velocity, Vector::new(-15.0, 0.0));

    let tiny = f64::from_bits(1);
    let mut sim = pair(Vector::new(tiny, tiny), false, false);
    EdgeForce::default().force(&mut sim, 1.0);
    close(node(&sim, "a").current_velocity.magnitude(), 15.0);
}

fn magnetic(field: f64) -> Magnetic {
    Magnetic {
        iterations: 1,
        strength: 1.0,
        field_angles: vec![Angle::new_degrees(field)],
    }
}

#[test]
fn magnetic_uses_the_actual_edge_on_the_first_tick() {
    let vertical = Vector::new(0.0, 10.0);
    let mut sim = pair(vertical, true, false);
    sim.forces.push(Force::Magnetic(magnetic(90.0)));
    sim.tick();
    assert_eq!(separation(&sim), vertical);
}

#[test]
fn magnetic_uses_the_nearest_axis_for_undirected_edges() {
    let impulse = |directed, reversed, fields: &[f64]| {
        let mut sim = pair(Vector::new(10.0, 0.0), directed, reversed);
        sim.iter_nodes(|_, _, _| {});
        let mut force = magnetic(0.0);
        force.field_angles = fields.iter().copied().map(Angle::new_degrees).collect();
        force.force(&mut sim, 1.0);
        node(&sim, "b").current_velocity
    };
    assert_eq!(impulse(false, true, &[0.0]), Vector::ZERO);
    // B is the source of the reversed edge. A positive half-turn moves B upward.
    close(impulse(true, true, &[0.0]).vy, 1.0);
    for fields in [&[45.0, 170.0][..], &[90.0], &[10.0, -10.0]] {
        assert_eq!(impulse(false, false, fields), impulse(false, true, fields));
    }
    close(
        impulse(false, false, &[45.0, 170.0]).vy,
        (-5f64).to_radians().sin(),
    );
    close(
        impulse(true, false, &[45.0, 170.0]).vy,
        22.5f64.to_radians().sin(),
    );
}

#[test]
fn magnetic_iterations_refine_the_predicted_heading() {
    let mut previous = 90.0;
    for iterations in [1, 2, 4] {
        let mut sim = pair(Vector::new(1.0, 0.0), true, false);
        sim.iter_nodes(|_, _, _| {});
        let mut force = magnetic(90.0);
        force.iterations = iterations;
        force.force(&mut sim, 1.0);
        let a = node(&sim, "a").current_velocity;
        let b = node(&sim, "b").current_velocity;
        assert_eq!(a + b, Vector::ZERO);
        let predicted = separation(&sim) + (b - a);
        let error = 90.0 - predicted.direction().value().to_degrees();
        assert!(error >= 0.0 && error < previous);
        if iterations > 1 {
            assert!(b.vx < 0.0, "second impulse must follow the new direction");
        }
        previous = error;
    }
}

#[test]
fn magnetic_limits_rotation_of_short_edges() {
    let mut force = magnetic(10.0);
    force.strength = 10.0;
    let mut sim = pair(Vector::new(1.0, 0.0), true, false);
    sim.forces.push(Force::Magnetic(force));
    sim.tick();
    let angle = separation(&sim).direction().value().to_degrees();
    assert!(angle > 0.0 && angle <= 10.0);
    while !sim.is_done() {
        sim.tick();
        assert!(separation(&sim).magnitude() < 1.1);
    }
    close(
        node(&sim, "a").current_position.vy + node(&sim, "b").current_position.vy,
        0.0,
    );
    assert!((separation(&sim).direction().value().to_degrees() - 10.0).abs() < 1.0);
}

#[test]
fn magnetic_handles_mixed_units_and_wraparound() {
    use irox_units::units::angle::AngleUnits;
    let v = Vector::new(10.0, 0.0);
    let mut force = magnetic(90.0);
    for angle in [
        Angle::new_degrees(90.0),
        Angle::new_radians(core::f64::consts::FRAC_PI_2),
        Angle::new(0.25, AngleUnits::Revolutions),
        Angle::new(5400.0, AngleUnits::Minutes),
        Angle::new(324_000.0, AngleUnits::Seconds),
        Angle::new(1600.0, AngleUnits::Mils),
    ] {
        force.field_angles = vec![angle];
        let f = force.get_force_for_vector(v);
        close(f.vx, 0.0);
        close(f.vy, core::f64::consts::FRAC_1_SQRT_2);
    }
    force.field_angles = vec![Angle::new_degrees(350.0), Angle::new_degrees(45.0)];
    close(force.get_force_for_vector(v).vy, (-5f64).to_radians().sin());
    assert_eq!(magnetic(0.99).get_force_for_vector(v), Vector::ZERO);
    assert!(magnetic(1.01).get_force_for_vector(v).vy > 0.0);
}

#[test]
fn magnetic_skips_undefined_headings_and_invalid_values() {
    let mut force = magnetic(90.0);
    for v in [
        Vector::ZERO,
        Vector::new(-0.0, 0.0),
        Vector::new(f64::INFINITY, 1.0),
        Vector::new(1.0, f64::NAN),
    ] {
        assert_eq!(force.get_force_for_vector(v), Vector::ZERO);
    }
    for length in [1e-300, 1.0, 1e300] {
        let f = force.get_force_for_vector(Vector::new(length, 0.0));
        close(f.vy / length.min(1.0), core::f64::consts::FRAC_1_SQRT_2);
    }
    let v = Vector::new(1.0, 0.0);
    force.field_angles.insert(0, Angle::new_degrees(f64::NAN));
    close(
        force.get_force_for_vector(v).vy,
        core::f64::consts::FRAC_1_SQRT_2,
    );
    force.strength = f64::NAN;
    assert_eq!(force.get_force_for_vector(v), Vector::ZERO);
    assert_eq!(magnetic(f64::NAN).get_force_for_vector(v), Vector::ZERO);
}

#[test]
fn magnetic_rejects_impulses_that_would_overflow_speed() {
    let mut sim = pair(Vector::ZERO, true, false);
    sim.params.velocity_decay = 1.0;
    sim.params.alpha_decay = 0.0;
    sim.iter_nodes(|_, _, n| n.current_velocity.vx = 1.3e308);
    sim.node_mut(&id("a"), |n| n.current_position.vx = -1.5e308);
    let mut force = magnetic(180.0);
    force.strength = 1.5e308;
    sim.forces.push(Force::Magnetic(force));
    sim.tick();
    assert!(sim.params.average_energy.is_finite());
    for name in ["a", "b"] {
        close(node(&sim, name).current_velocity.vy, 0.0);
    }
}

#[test]
fn magnetic_and_spring_converge_across_the_angle_wrap() {
    let mut sim = pair(Vector::new(1.0, 0.0), true, false);
    let mut force = magnetic(350.0);
    force.strength = 10.0;
    sim.forces = vec![Force::Edge(EdgeForce::default()), Force::Magnetic(force)];
    for _ in 0..300 {
        sim.tick();
        assert!(sim.params.average_energy.is_finite());
    }
    let v = separation(&sim);
    assert!((v.magnitude() - 30.0).abs() < 0.01);
    assert!((v.direction().value().to_degrees() + 10.0).abs() < 1.0);
}

#[test]
fn edge_forces_need_only_a_shared_graph_borrow_after_placement() {
    let mut sim = pair(Vector::new(100.0, 0.0), true, false);
    sim.iter_nodes(|_, _, _| {});
    let graph = Rc::clone(&sim.graph);
    let _reader = graph.borrow();
    EdgeForce::default().force(&mut sim, 1.0);
    magnetic(90.0).force(&mut sim, 1.0);
    close(node(&sim, "a").current_velocity.vx, 35.0);
    assert!(node(&sim, "b").current_velocity.vy > 0.0);
}

#[test]
fn edge_forces_place_replacement_endpoints_with_the_same_graph_size() {
    let mut sim = pair(Vector::new(100.0, 0.0), true, false);
    sim.iter_nodes(|_, _, _| {});
    sim.iter_edges(|_, _| {});
    {
        let mut graph = sim.graph.borrow_mut();
        graph.remove_node(&id("a"));
        graph.add_node(Node::from_id("c".into()).into()).unwrap();
        graph
            .add_edge(
                Edge::Directed {
                    descriptor: EdgeDescriptor(Identifier::from("ab").into()),
                    from: id("c"),
                    to: id("b"),
                }
                .into(),
            )
            .unwrap();
    }

    EdgeForce::default().force(&mut sim, 1.0);
    close(node(&sim, "c").current_velocity.vx, 35.0);
    close(node(&sim, "b").current_velocity.vx, -35.0);
    close(node(&sim, "a").current_velocity.vx, 0.0);
}

#[test]
fn edge_forces_share_topology_but_recompute_motion_on_each_pass() {
    let mut sim = pair(Vector::new(10.0, 0.0), true, false);
    let graph = Rc::clone(&sim.graph);
    let lengths = RefCell::new(Vec::new());
    sim.apply_edge_forces(3, |edge, delta, _, _| {
        lengths.borrow_mut().push(delta.vx);
        graph.borrow_mut().remove_edge(&edge.id);
        (Vector::new(1.0, 0.0), Vector::new(-1.0, 0.0))
    });
    assert_eq!(*lengths.borrow(), [10.0, 8.0, 6.0]);
    EdgeForce::default().force(&mut sim, 1.0);
    close(node(&sim, "a").current_velocity.vx, 3.0);
    close(node(&sim, "b").current_velocity.vx, -3.0);
}
