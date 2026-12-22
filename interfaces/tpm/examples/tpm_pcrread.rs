// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use irox_tpm::alg::HashType;
use irox_tpm::{TpmError, TPM};

#[allow(clippy::print_stdout)]
fn main() -> Result<(), TpmError> {
    let mut tpm = TPM::open("/dev/tpmrm0")?;

    let res = tpm.read_pcrs(HashType::Sha256)?;
    println!("{res:#?}");

    Ok(())
}
