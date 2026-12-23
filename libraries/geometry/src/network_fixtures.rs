// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Synthetic graph drawings in arbitrary layout units. Each undirected edge
//! refers to two indices in the position array and appears exactly once.

use crate::Vector;
use alloc::vec::Vec;

#[derive(Default)]
pub struct Network {
    pub positions: Vec<Vector<f64>>,
    pub roles: Vec<&'static str>,
    pub edges: Vec<(usize, usize)>,
}

impl Network {
    fn node(&mut self, position: Vector<f64>, role: &'static str) -> usize {
        let id = self.positions.len();
        self.positions.push(position);
        self.roles.push(role);
        id
    }

    fn child(&mut self, parent: usize, position: Vector<f64>, role: &'static str) -> usize {
        let id = self.node(position, role);
        self.edges.push((parent, id));
        id
    }
}

/// Two core switches serve 24 buildings. Each building has a redundant
/// distribution pair, eight dual-homed access switches and 192 endpoints.
pub fn campus() -> Network {
    let mut net = Network::default();
    let left = net.node(Vector::new(-20.0, 0.0), "Core switch");
    let right = net.child(left, Vector::new(20.0, 0.0), "Core switch");

    for building in 0..24 {
        let center = Vector::new(
            (f64::from(building % 6) - 2.5) * 140.0,
            (f64::from(building / 6) - 1.5) * 110.0,
        );
        let a = net.child(left, center - Vector::new(7.0, 0.0), "Distribution switch");
        let b = net.child(right, center + Vector::new(7.0, 0.0), "Distribution switch");
        net.edges.push((a, b));

        for x in [-45.0, -15.0, 15.0, 45.0] {
            for y in [-22.0, 22.0] {
                let closet = center + Vector::new(x, y);
                let access = net.child(a, closet, "Access switch");
                net.edges.push((b, access));
                for desk in 0..24 {
                    let dx = (f64::from(desk % 6) - 2.5) * 3.0;
                    let dy = (f64::from(desk / 6) - 1.5) * 3.0;
                    net.child(access, closet + Vector::new(dx, dy), "Endpoint");
                }
            }
        }
    }
    net
}

/// An 18 by 12 substation mesh with four radial feeders per station.
/// Dense districts have five loads per tap and rural districts have two.
pub fn regional_grid() -> Network {
    const COLUMNS: usize = 18;
    const ROWS: usize = 12;
    let mut grid = Network::default();
    let mut stations = Vec::new();
    let mut above = [None; COLUMNS];
    for row in 0..ROWS {
        let mut left = None;
        for (column, previous) in above.iter_mut().enumerate() {
            let id = stations.len();
            // Stagger the stations within their districts to vary line lengths.
            let x = (column as f64 - 8.5) * 160.0 + (id * 7 % 11) as f64 * 2.0 - 10.0;
            let y = (row as f64 - 5.5) * 160.0 + (id * 3 % 13) as f64 * 2.0 - 12.0;
            let center = Vector::new(x, y);
            let urban = (column / 3 + row / 3).is_multiple_of(3);
            let role = if urban {
                "Urban substation"
            } else {
                "Rural substation"
            };
            let station = grid.node(center, role);
            if let Some(west) = left.replace(station) {
                grid.edges.push((west, station));
            }
            if let Some(north) = previous.replace(station) {
                grid.edges.push((north, station));
            }
            stations.push((station, center, urban));
        }
    }

    for (station, center, urban) in stations {
        let loads = if urban { 5 } else { 2 };
        let spacing = if urban { 0.75 } else { 1.0 };
        let mut along = Vector::new(6.0, 2.0 + (station % 5) as f64) * spacing;
        for feeder in 0..4 {
            let across = Vector::new(-along.vy, along.vx);
            let mut previous = station;
            let taps = 6 + (station + feeder) % 5;
            // Each feeder can turn independently beyond its midpoint.
            let bend = ((station * 3 + feeder * 5) % 7) as f64 / 8.0 - 0.375;
            for step in 1..=taps {
                let turn = step.saturating_sub(taps / 2) as f64 * bend;
                let position = center + along * step as f64 + across * turn;
                let tap = grid.child(previous, position, "Feeder tap");
                previous = tap;
                // Alternate the side of the feeder served by each tap.
                let side = if step.is_multiple_of(2) { 0.5 } else { -0.5 };
                for load in 0..loads {
                    let offset = (f64::from(load) - f64::from(loads - 1) * 0.5) / 8.0;
                    grid.child(tap, position + across * side + along * offset, "Load");
                }
            }
            along = across;
        }
    }
    grid
}
