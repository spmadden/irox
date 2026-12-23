// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Render a regional substation mesh, all feeders, and every urban and rural load.
//! Use `--fdp` for live playback or `--ticks N` for headless timing.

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

    #[test]
    #[ignore = "full all-pairs FDP tick, run in release mode"]
    fn regional_grid_fdp() -> Result<(), String> {
        super::network::tests::check_fdp(super::regional_grid())
    }
}
