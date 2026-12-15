// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

use crate::fdp::{edge_direction, Simulation, SimulationWorkingEdge};
use core::f64::consts::TAU;
use core::hash::{Hash, Hasher};
use irox_geometry::Vector;
use std::hash::DefaultHasher;

#[derive(Debug, Copy, Clone)]
pub struct EdgeForce {
    pub distance: f64,
    pub iterations: usize,
    /// Fraction of the stretch corrected per pass, scaled by alpha and capped at one.
    /// Defaults to the reciprocal of the smaller endpoint degree.
    /// Nonpositive and nonfinite values disable the spring.
    pub strength: Option<f64>,
}
impl Default for EdgeForce {
    fn default() -> Self {
        Self {
            distance: 30.0,
            iterations: 1,
            strength: None,
        }
    }
}
impl EdgeForce {
    #[must_use]
    pub fn with_distance(mut self, distance: f64) -> Self {
        self.distance = distance;
        self
    }
    #[must_use]
    pub fn with_iterations(mut self, iterations: usize) -> Self {
        self.iterations = iterations;
        self
    }
    #[must_use]
    pub fn with_fixed_strength(mut self, strength: Option<f64>) -> Self {
        self.strength = strength;
        self
    }
    pub(crate) fn force(&mut self, sim: &mut Simulation, alpha: f64) {
        #[cfg(feature = "profiling")]
        profiling::scope!("Edge::force");
        if !alpha.is_finite() || alpha <= 0.0 || !self.distance.is_finite() || self.distance < 0.0 {
            return;
        }
        if self.strength.is_some_and(|k| !k.is_finite() || k <= 0.0) {
            return;
        }
        sim.apply_edge_forces(self.iterations, |edge, delta, left, right| {
            let length = delta.vx.hypot(delta.vy);
            if !length.is_finite() || (length == 0.0 && self.distance == 0.0) {
                return (Vector::ZERO, Vector::ZERO);
            }
            let direction = if length == 0.0 {
                // Predicted positions can coincide even on an extended spring.
                let current = right.motion().0 - left.motion().0;
                let distance = current.vx.hypot(current.vy);
                if distance > 0.0 && distance.is_finite() {
                    edge_direction(current, distance)
                } else {
                    coincident_direction(edge)
                }
            } else {
                edge_direction(delta, length)
            };
            let left = left.num_edges.max(1.0);
            let right = right.num_edges.max(1.0);
            let strength = self.strength.unwrap_or_else(|| left.min(right).recip());
            let gain = (alpha * strength).min(1.0);
            let correction = direction * ((length - self.distance) * gain);
            let bias = left / (left + right);
            (correction * (1.0 - bias), correction * -bias)
        });
    }
}

// Give coincident nodes a reproducible axis without biasing every pair in the same
// direction. Swapping the endpoints must reverse the vector.
fn coincident_direction(edge: &SimulationWorkingEdge) -> Vector<f64> {
    let mut hasher = DefaultHasher::new();
    let (first, second, sign) = if edge.left < edge.right {
        (&edge.left, &edge.right, 1.0)
    } else {
        (&edge.right, &edge.left, -1.0)
    };
    (first, second).hash(&mut hasher);
    let angle = TAU * (hasher.finish() as f64 / u64::MAX as f64);
    let (sin, cos) = angle.sin_cos();
    Vector::new(cos, sin) * sign
}
