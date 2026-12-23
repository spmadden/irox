// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Render a regional substation mesh, all feeders, and every urban and rural load.

mod network;

use irox_geometry::network_fixtures::regional_grid;

fn main() -> Result<(), String> {
    network::run("Regional power grid", regional_grid())
}

#[cfg(test)]
mod tests {
    #[test]
    fn full_regional_grid() -> Result<(), String> {
        super::network::check(
            super::regional_grid(),
            27_873,
            28_059,
            "urban substation",
            72,
        )
    }
}
