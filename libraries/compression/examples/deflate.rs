// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors

//! Encode a file: cargo run -p irox-compression --example deflate --features std -- zlib input output
use irox_bits::MutBits;
use irox_compression::deflate::{DeflateFormat, Deflater};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let format = match args.get(1).map(String::as_str) {
        Some("raw") => DeflateFormat::Raw,
        Some("zlib") => DeflateFormat::Zlib,
        Some("gzip") => DeflateFormat::Gzip,
        _ => return Err("usage: deflate raw|zlib|gzip INPUT OUTPUT".into()),
    };
    let input = args.get(2).ok_or("missing input path")?;
    let output = args.get(3).ok_or("missing output path")?;
    let mut encoder = Deflater::new(format);
    encoder.write_all_bytes(&std::fs::read(input)?)?;
    std::fs::write(output, encoder.into_bytes()?)?;
    Ok(())
}
