// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_time::epoch::UnixTimestamp;
use irox_time::Duration;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn verify(
    certificates: &[u8],
    fingerprints: &[[u8; 20]],
    signature: &[u8],
    executable: &Path,
) -> io::Result<()> {
    // OpenPGP v4 records whole seconds. Drop the clock's subsecond part before
    // conversion to IROX time so rounding cannot advance it across a boundary.
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let now = UnixTimestamp::from_offset(Duration::from_seconds(elapsed.as_secs()));
    irox_openpgp::release::verify_pinned_release(
        certificates,
        fingerprints,
        signature,
        BufReader::new(File::open(executable)?),
        now,
    )
}
