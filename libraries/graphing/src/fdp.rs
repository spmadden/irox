// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

#![allow(clippy::redundant_closure_for_method_calls)]

extern crate alloc;
mod centering;
mod collision;
mod edge;
pub mod magnetic;
mod repulsive;
#[cfg(test)]
mod tests;

pub use centering::*;
pub use collision::*;
pub use edge::*;
pub use repulsive::*;

use crate::fdp::magnetic::Magnetic;
use crate::{Graph, SharedEdgeIdentifier, SharedNode, SharedNodeIdentifier};
use alloc::rc::Rc;
use core::cell::RefCell;
use core::fmt::{Debug, Formatter};
use irox_geometry::{Point, Vector};
use irox_tools::map::OrderedHashMap;
use irox_units::units::angle::Angle;

const INITIAL_RADIUS: f64 = 1.0;
const INITIAL_ANGLE: Angle =
    Angle::new_radians(core::f64::consts::PI / 0.763_932_022_500_210_3_f64);

#[derive(Debug, Clone)]
pub enum Force {
    Centering(Centering),
    Edge(EdgeForce),
    Repulsive(Repulsive),
    Collision(Collision),
    Magnetic(Magnetic),
}
impl Force {
    pub fn force(&self, sim: &mut Simulation, alpha: f64) {
        match &self {
            Force::Centering(mut p) => p.force(sim, alpha),
            Force::Edge(mut e) => e.force(sim, alpha),
            Force::Repulsive(mut r) => r.force(sim, alpha),
            Force::Collision(mut c) => c.force(sim, alpha),
            Force::Magnetic(m) => m.force(sim, alpha),
        }
    }
}
#[derive(Debug, Copy, Clone)]
pub struct SimulationParams {
    pub alpha: f64,
    pub alpha_min: f64,
    pub alpha_decay: f64,
    pub alpha_target: f64,
    pub velocity_decay: f64,
    pub target_iterations: u32,
    pub tick: u64,
    pub reset_velocity_on_next_tick: bool,
    pub average_energy: f64,
    pub halt_on_energy: bool,
}
impl SimulationParams {
    #[must_use]
    pub fn with_target_iterations(&self, iterations: u32) -> Self {
        let alpha_decay = 1. - self.alpha_min.powf(1. / iterations as f64);
        Self {
            alpha_decay,
            ..*self
        }
    }
    pub fn update_target_iterations(&mut self) {
        self.alpha_decay = 1. - self.alpha_min.powf(1. / self.target_iterations as f64);
    }
    pub fn is_done(&self) -> bool {
        if self.halt_on_energy {
            self.average_energy < 0.1
        } else {
            self.alpha < self.alpha_min
        }
    }
    pub(crate) fn tick(&mut self) -> f64 {
        let is_done_pre = self.is_done();
        self.alpha += (self.alpha_target - self.alpha) * self.alpha_decay;
        // self.alpha = self.alpha.max(self.alpha_min);
        self.tick += 1;
        let is_done_post = self.is_done();
        self.reset_velocity_on_next_tick = is_done_post && !is_done_pre;
        self.alpha
    }
}
impl Default for SimulationParams {
    fn default() -> Self {
        let alpha_min = 0.001f64;
        let target_iterations = 300u32;
        let alpha_decay = 1. - alpha_min.powf(1. / target_iterations as f64);
        Self {
            alpha: 1.0,
            alpha_min,
            alpha_decay,
            alpha_target: 0.0,
            velocity_decay: 0.6,
            tick: 0,
            target_iterations,
            reset_velocity_on_next_tick: false,
            average_energy: f64::INFINITY,
            halt_on_energy: false,
        }
    }
}
pub struct SimulationWorkingNode {
    pub node: SharedNodeIdentifier,
    pub num_edges: f64,
    pub current_position: Vector<f64>,
    pub current_velocity: Vector<f64>,
    pub fixed_position: Option<Point<f64>>,
}
impl SimulationWorkingNode {
    fn motion(&self) -> (Vector<f64>, Vector<f64>) {
        match self.fixed_position {
            Some(position) => (position.to_vector(), Vector::ZERO),
            None => (self.current_position, self.current_velocity),
        }
    }
}
impl Debug for SimulationWorkingNode {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SimulationWorkingNode")
            .field("node", &self.node)
            .field("num_edges", &self.num_edges)
            .field("current_position", &self.current_position)
            .field("current_velocity", &self.current_velocity)
            .field("fixed_position", &self.fixed_position)
            .finish()
    }
}
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct SimulationWorkingEdge {
    pub id: SharedEdgeIdentifier,
    pub left: SharedNodeIdentifier,
    pub right: SharedNodeIdentifier,
    pub directed: bool,
}

fn edge_direction(delta: Vector<f64>, length: f64) -> Vector<f64> {
    let direction = delta / length;
    if length.is_subnormal() {
        // A subnormal length may have rounded down to a single bit.
        return direction / direction.vx.hypot(direction.vy);
    }
    direction
}

impl SimulationWorkingEdge {
    fn endpoints<'a>(
        &self,
        sim: &'a Simulation,
    ) -> Option<(&'a SimulationWorkingNode, &'a SimulationWorkingNode)> {
        Some((
            sim.working_nodes.get(&self.left)?,
            sim.working_nodes.get(&self.right)?,
        ))
    }

    pub fn get_edge_vector(&self, sim: &Simulation) -> Vector<f64> {
        let mut pt1 = Vector::<f64>::default();
        sim.node(&self.left, |n| {
            pt1 += n.current_position;
        });
        let mut pt2 = Vector::<f64>::default();
        sim.node(&self.right, |n| {
            pt2 += n.current_position;
        });

        pt2 - pt1
    }
}
pub trait InitialNodePlacer {
    fn place_node(&mut self, node: &mut SharedNode, working: &mut SimulationWorkingNode);
}
#[derive(Debug, Clone)]
pub struct DefaultNodePlacement {
    initial_radius: f64,
    last_idx: usize,
}
impl DefaultNodePlacement {
    #[must_use]
    pub fn with_initial_radius(mut self, radius: f64) -> Self {
        self.initial_radius = radius;
        self
    }
}
impl Default for DefaultNodePlacement {
    fn default() -> Self {
        Self {
            last_idx: 0,
            initial_radius: INITIAL_RADIUS,
        }
    }
}
impl InitialNodePlacer for DefaultNodePlacement {
    fn place_node(&mut self, _node: &mut SharedNode, working: &mut SimulationWorkingNode) {
        let idx = self.last_idx;
        let init_radius = self.initial_radius * (0.5 + idx as f64).sqrt();
        let init_angle = INITIAL_ANGLE * (idx as f64);
        let current_position = Vector {
            vx: init_radius * init_angle.cos(),
            vy: init_radius * init_angle.sin(),
        };
        working.current_position = current_position;
        self.last_idx += 1;
    }
}
pub type Shared<T> = Rc<RefCell<T>>;
pub struct Simulation {
    pub graph: Shared<Graph>,
    pub forces: Vec<Force>,

    pub working_nodes: OrderedHashMap<SharedNodeIdentifier, SimulationWorkingNode>,
    pub working_edges: OrderedHashMap<SharedEdgeIdentifier, SimulationWorkingEdge>,

    pub params: SimulationParams,
    pub placement: Box<dyn InitialNodePlacer>,
}

impl Simulation {
    pub fn new(
        params: SimulationParams,
        forces: Vec<Force>,
        graph: Shared<Graph>,
        placement: Box<dyn InitialNodePlacer>,
    ) -> Self {
        Self {
            working_nodes: Default::default(),
            working_edges: Default::default(),
            graph,
            params,
            forces,
            placement,
        }
    }
    pub fn is_done(&self) -> bool {
        self.params.is_done()
    }
    pub fn restart(&mut self) {
        self.params.alpha = 1.0;
        self.params.reset_velocity_on_next_tick = true;
        self.params.average_energy = f64::INFINITY;
    }
    pub fn stepping<F: FnMut(&Simulation)>(&mut self, mut on_step: F) {
        while !self.is_done() {
            self.tick();
            on_step(self);
        }
    }
    fn edge_snapshot(&mut self) -> Vec<SimulationWorkingEdge> {
        let graph = self.graph.borrow();
        let mut edges = Vec::with_capacity(graph.edges.len());
        for (id, edge) in &graph.edges {
            edge.get(|edge| {
                let (left, right) = edge.get_sides();
                let current = SimulationWorkingEdge {
                    id: id.clone(),
                    left: left.clone(),
                    right: right.clone(),
                    directed: edge.is_directed(),
                };
                // An edge ID can be reused with different endpoints or direction.
                if let Some(cached) = self.working_edges.get_mut(id) {
                    if *cached != current {
                        cached.clone_from(&current);
                    }
                } else {
                    self.working_edges.insert(id.clone(), current.clone());
                }
                edges.push(current);
            });
        }
        edges
    }

    pub fn iter_edges<F: FnMut(SimulationWorkingEdge, &mut Simulation)>(&mut self, mut each: F) {
        for edge in self.edge_snapshot() {
            each(edge, self);
        }
    }

    // Each pass sees all previous impulses, including those on adjacent edges.
    fn apply_edge_forces<F>(&mut self, iterations: usize, impulses: F)
    where
        F: Fn(
            &SimulationWorkingEdge,
            Vector<f64>,
            &SimulationWorkingNode,
            &SimulationWorkingNode,
        ) -> (Vector<f64>, Vector<f64>),
    {
        if iterations == 0 {
            return;
        }
        // Place new nodes in graph order. A replacement can leave the count
        // unchanged, so retry a missing endpoint once per force application.
        let mut placed = self.working_nodes.len() < self.graph.borrow().nodes.len();
        if placed {
            self.iter_nodes(|_, _, _| {});
        }
        let edges = self.edge_snapshot();
        for _ in 0..iterations {
            for edge in &edges {
                if edge.left == edge.right {
                    continue;
                }
                let mut endpoints = edge.endpoints(self);
                if endpoints.is_none() && !placed {
                    self.iter_nodes(|_, _, _| {});
                    placed = true;
                    endpoints = edge.endpoints(self);
                }
                let Some((left, right)) = endpoints else {
                    continue;
                };
                let (left_pos, left_vel) = left.motion();
                let (right_pos, right_vel) = right.motion();
                let delta = (right_pos - left_pos) + (right_vel - left_vel);
                if !delta.vx.is_finite() || !delta.vy.is_finite() {
                    continue;
                }
                let (dl, dr) = impulses(edge, delta, left, right);
                let left_vel = left_vel + dl;
                let right_vel = right_vel + dr;
                // Reject the whole update if either endpoint would overflow.
                let valid = |position: Vector<f64>, velocity: Vector<f64>| {
                    let v = velocity * self.params.velocity_decay;
                    let next = position + v;
                    next.vx.is_finite() && next.vy.is_finite() && v.vx.hypot(v.vy).is_finite()
                };
                let move_left = left.fixed_position.is_none();
                let move_right = right.fixed_position.is_none();
                if (move_left && !valid(left_pos, left_vel))
                    || (move_right && !valid(right_pos, right_vel))
                {
                    continue;
                }
                if move_left {
                    self.node_mut(&edge.left, |node| node.current_velocity = left_vel);
                }
                if move_right {
                    self.node_mut(&edge.right, |node| node.current_velocity = right_vel);
                }
            }
        }
    }

    pub fn iter_nodes<
        F: FnMut(&SharedNodeIdentifier, &mut SharedNode, &mut SimulationWorkingNode),
    >(
        &mut self,
        mut each: F,
    ) {
        for (id, node) in &mut self.graph.borrow_mut().nodes {
            let working = self
                .working_nodes
                .entry(id.clone())
                .or_insert_with_key(|id| {
                    let num_edges = node.all_edges(|v| v.map(|v| v.len())).unwrap_or_default();
                    let mut new = SimulationWorkingNode {
                        node: id.clone(),
                        num_edges: num_edges as f64,
                        current_position: Default::default(),
                        current_velocity: Default::default(),
                        fixed_position: None,
                    };
                    self.placement.place_node(node, &mut new);
                    new
                });
            each(id, node, working);
        }
    }
    pub fn node<F: FnMut(&SimulationWorkingNode)>(&self, id: &SharedNodeIdentifier, mut each: F) {
        if let Some(working) = self.working_nodes.get(id) {
            each(working);
        }
    }
    pub fn node_mut<F: FnMut(&mut SimulationWorkingNode)>(
        &mut self,
        id: &SharedNodeIdentifier,
        mut each: F,
    ) {
        if let Some(working) = self.working_nodes.get_mut(id) {
            each(working);
        } else {
            let mut graph = self.graph.borrow_mut();
            if let Some(node) = graph.nodes.get_mut(id) {
                let num_edges = node.all_edges(|v| v.map(|v| v.len())).unwrap_or_default();

                let mut new = SimulationWorkingNode {
                    node: id.clone(),
                    num_edges: num_edges as f64,
                    current_position: Default::default(),
                    current_velocity: Default::default(),
                    fixed_position: None,
                };
                self.placement.place_node(node, &mut new);
                each(&mut new);
                self.working_nodes.insert(id.clone(), new);
            }
        }
    }

    pub fn tick(&mut self) {
        #[cfg(feature = "profiling")]
        profiling::scope!("FDP::tick");
        if self.params.reset_velocity_on_next_tick {
            self.params.reset_velocity_on_next_tick = false;
            self.iter_nodes(|_id, _node, working| {
                working.current_velocity = Vector::default();
            });
        }
        if self.is_done() {
            return;
        }
        let alpha = self.params.tick();

        for working in self.working_nodes.values_mut() {
            if let Some(node) = self.graph.borrow_mut().nodes.get_mut(&working.node) {
                let _ = node.read_lock().map(|node| {
                    working.num_edges = node.all_edges.len() as f64;
                });
            }
        }
        // apply forces
        {
            #[cfg(feature = "profiling")]
            profiling::scope!("FDP::tick::apply_forces");
            for f in self.forces.clone() {
                f.clone().force(self, alpha);
            }
        }
        {
            #[cfg(feature = "profiling")]
            profiling::scope!("FDP::tick::update-positions");
            let decay = self.params.velocity_decay;
            let mut energy = 0.0f64;
            let mut count = 0.0;
            self.iter_nodes(|_id, _node, working| {
                // finalize node position & velocity
                if let Some(fp) = working.fixed_position {
                    working.current_position = fp.to_vector();
                    working.current_velocity = Vector::default();
                } else {
                    working.current_velocity *= decay;
                    let v = working.current_velocity;
                    working.current_position += v;
                }
                let v = working.current_velocity;
                // A sum of finite speeds can overflow even when the mean is finite.
                count += 1.0;
                energy += (v.vx.hypot(v.vy) - energy) / count;
            });
            self.params.average_energy = energy;
        }
    }
}
