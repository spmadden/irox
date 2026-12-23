// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Reproduce the point sets used to compare the Rust D3 and irox quadtrees.

use irox_geometry::Vector;
use irox_units::units::angle::Angle;

pub const SEED: u64 = 0x7145_01A2_F9C3_8D67;

#[derive(Debug, Clone, Copy)]
pub enum Distribution {
    Uniform,
    Grid,
    Duplicates,
    Line,
    Axes,
    Extreme,
    Clusters,
}

/// Xorshift64 with a fixed sequence across 32-bit and 64-bit hosts.
pub struct Generator(u64);

impl Generator {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 * 2.0_f64.powi(-53)
    }

    pub fn next_len(&mut self) -> usize {
        (self.next() % 300 + 1) as usize
    }

    pub fn generate(
        &mut self,
        distribution: Distribution,
        n: usize,
    ) -> Result<Vec<Vector<f64>>, &'static str> {
        let scale = match distribution {
            Distribution::Extreme => 2.0_f64.powi((self.next() % 1920) as i32 - 960),
            _ => 2048.0,
        };
        let mut points = Vec::with_capacity(n);
        for i in 0..n {
            // Draw both coordinates even when projecting onto a line or reusing a point.
            let x = (self.unit() - 0.5) * scale;
            let y = (self.unit() - 0.5) * scale;
            let point = match distribution {
                Distribution::Grid => Vector::new((x / 128.0).floor(), (y / 128.0).floor()),
                Distribution::Duplicates if i > 0 && !self.next().is_multiple_of(3) => {
                    let index = (self.next() % i as u64) as usize;
                    *points
                        .get(index)
                        .ok_or("Missing point selected for duplication")?
                }
                Distribution::Line => Vector::new(x, x * 0.5 - 0.1),
                Distribution::Axes if i.is_multiple_of(2) => Vector::new(x, 0.0),
                Distribution::Axes => Vector::new(0.0, y),
                Distribution::Clusters => {
                    let center = (i % 5) as f64;
                    Vector::new(x * 1e-8 + center, y * 1e-8 + center)
                }
                Distribution::Uniform | Distribution::Duplicates | Distribution::Extreme => {
                    Vector::new(x, y)
                }
            };
            points.push(point);
        }
        Ok(points)
    }
}

/// Mirror the unit-radius default placement in irox-graphing's FDP simulation.
pub fn spiral(n: usize) -> Vec<Vector<f64>> {
    const INITIAL_ANGLE: Angle =
        Angle::new_radians(core::f64::consts::PI / 0.763_932_022_500_210_3_f64);
    (0..n)
        .map(|i| {
            let radius = (0.5 + i as f64).sqrt();
            let angle = INITIAL_ANGLE * (i as f64);
            Vector::new(radius * angle.cos(), radius * angle.sin())
        })
        .collect()
}
