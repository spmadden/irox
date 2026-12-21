// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_tpm::clock::TpmsTimeInfo;
use irox_tpm::{TpmError, TPM};

#[test]
pub fn getrandom() -> Result<(), TpmError> {
    let mut tpm = TPM::open("/dev/tpmrm0")?;

    let info = tpm.read_clock()?;
    println!("{info:#?}");
    let info2 = tpm.read_clock()?;
    assert_ne!(info, info2);
    assert_ne!(info, TpmsTimeInfo::default());
    Ok(())
}
