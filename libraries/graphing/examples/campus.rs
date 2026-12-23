// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Render the entire switching hierarchy of a synthetic corporate campus.
//! Use `--fdp` for live playback or `--ticks N` for headless timing.

mod network;

use irox_geometry::network_fixtures::campus;

fn main() -> Result<(), String> {
    network::run("Corporate campus network", campus())
}

#[cfg(test)]
mod tests {
    #[test]
    fn full_campus() -> Result<(), String> {
        super::network::check(super::campus(), 4_850, 5_065, "core switch", 2)
    }

    #[test]
    #[ignore = "full all-pairs FDP tick, run in release mode"]
    fn campus_fdp() -> Result<(), String> {
        super::network::tests::check_fdp(super::campus())
    }
}
