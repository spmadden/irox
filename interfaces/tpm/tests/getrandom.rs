// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_tools::hex::HexDump;
use irox_tpm::{TpmError, TPM};

#[test]
pub fn getrandom() -> Result<(), TpmError> {
    let mut tpm = TPM::open("/dev/tpmrm0")?;

    let mut buf = [0u8; 0x32];
    tpm.get_random(&mut buf)?;
    buf.as_slice().hexdump();

    assert_ne!(&buf, &[0u8; 0x32]);
    Ok(())
}
