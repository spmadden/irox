// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

fn main() -> std::io::Result<()> {
    // Cargo supplies TARGET to build scripts, including for cross-compiles.
    let target = std::env::var("TARGET").map_err(std::io::Error::other)?;
    println!("cargo::rustc-env=IROX_BUILD_TARGET={target}");
    println!("cargo::rerun-if-changed=build.rs");
    Ok(())
}
