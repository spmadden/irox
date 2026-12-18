// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_winpe::authenticode::verify_pinned_authenticode_file;
use std::fs::OpenOptions;
use std::io::{self, ErrorKind};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

/// Verify the embedded PE signature and authorize the actual signer's leaf DER
/// certificate by its SHA-256 digest. Pins are provisioned by the application.
pub(crate) fn verify(path: &Path, publishers: &[[u8; 32]]) -> io::Result<()> {
    if publishers.is_empty() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "no trusted Windows publishers",
        ));
    }
    const FILE_SHARE_READ: u32 = 1;
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    verify_pinned_authenticode_file(&mut file, publishers)
        .map_err(|err| io::Error::new(ErrorKind::PermissionDenied, err))
}
