// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

use crate::fdp::{edge_direction, Simulation};
use core::f64::consts::{FRAC_PI_2, PI};
use irox_geometry::Vector;
use irox_units::units::angle::Angle;

#[derive(Debug, Clone)]
pub struct Magnetic {
    pub iterations: usize,
    /// Maximum impulse per endpoint before cooling. Nonpositive and nonfinite values disable it.
    pub strength: f64,
    /// Directed edges follow the nearest heading. Undirected edges follow the nearest axis.
    pub field_angles: Vec<Angle>,
}
impl Magnetic {
    fn enabled(&self) -> bool {
        self.strength.is_finite() && self.strength > 0.0 && !self.field_angles.is_empty()
    }

    pub fn force(&self, sim: &mut Simulation, alpha: f64) {
        if !self.enabled() || !alpha.is_finite() || alpha <= 0.0 {
            return;
        }
        #[cfg(feature = "profiling")]
        profiling::scope!("Magnetic::force");
        sim.apply_edge_forces(self.iterations, |edge, delta, _, _| {
            let impulse = self.impulse(delta, edge.directed) * alpha.min(1.0);
            (impulse * -1.0, impulse)
        });
    }

    /// Returns the transverse impulse on the target of a directed edge before cooling.
    pub fn get_force_for_vector(&self, v: Vector<f64>) -> Vector<f64> {
        if !self.enabled() {
            return Vector::ZERO;
        }
        self.impulse(v, true)
    }

    fn impulse(&self, v: Vector<f64>, directed: bool) -> Vector<f64> {
        let length = v.vx.hypot(v.vy);
        if !length.is_finite() || length == 0.0 {
            return Vector::ZERO;
        }

        // Use the same heading in either endpoint order, including at field ties.
        let heading = if !directed && (v.vx < 0.0 || (v.vx == 0.0 && v.vy < 0.0)) {
            (v * -1.0).direction()
        } else {
            v.direction()
        };
        let mut best = f64::INFINITY;
        for field in &self.field_angles {
            // angle_between returns its argument's units. Keep the error in radians
            // for every field unit and preserve the positive half-turn convention.
            let mut error = -field.angle_between(heading).value();
            if error <= -PI {
                error = PI;
            }
            if !directed {
                if error > FRAC_PI_2 {
                    error -= PI;
                } else if error <= -FRAC_PI_2 {
                    error += PI;
                }
            }
            if error.abs() < best.abs() {
                best = error;
            }
        }
        if !best.is_finite() || best.abs() < 1.0f64.to_radians() {
            return Vector::ZERO;
        }

        // With two free endpoints the relative impulse is twice this value.
        // Bounding strength by length keeps the turn within the remaining error
        // since 2 * sin(error / 2) <= error for positive errors.
        let magnitude = self.strength.min(length) * (best / 2.0).sin();
        let direction = edge_direction(v, length);
        Vector::new(-direction.vy, direction.vx) * magnitude
    }
}
