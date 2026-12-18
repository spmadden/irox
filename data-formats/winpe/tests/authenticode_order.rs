// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

#![cfg(feature = "authenticode")]

#[cfg(test)]
mod tests {
    use irox_tools::hex;
    use irox_winpe::authenticode::verify_pinned_authenticode_file;
    use std::fs::File;
    use std::io;
    use std::path::Path;

    const PUBLISHER_A: [u8; 32] =
        hex!("977F0A351A4C9F13DED8EE71262D0D1FF770E6192C9565FD810542592DB924F8");
    const PUBLISHER_B: [u8; 32] =
        hex!("8B821259564A8387EBC9399FCAEF4D9C4B2B945AEA7BD9AE7C04E95EA84C92B2");

    fn verified_publishers(file_name: &str) -> io::Result<(bool, bool)> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/wire_order")
            .join(file_name);
        let mut file = File::open(path)?;
        Ok((
            verify_pinned_authenticode_file(&mut file, &[PUBLISHER_A]).is_ok(),
            verify_pinned_authenticode_file(&mut file, &[PUBLISHER_B]).is_ok(),
        ))
    }

    #[test]
    fn each_signer_verifies_its_own_encoded_attributes() {
        // B precedes A in the encoded SignerInfos set. A signed a noncanonical
        // attribute order, and B signed canonical order. Both use long-form lengths.
        assert_eq!(
            verified_publishers("wire-signed.bin").unwrap(),
            (true, true)
        );
    }

    #[test]
    fn changing_only_one_attribute_order_invalidates_only_that_signer() {
        assert_eq!(
            verified_publishers("a-reordered.bin").unwrap(),
            (false, true)
        );
        assert_eq!(
            verified_publishers("b-reordered.bin").unwrap(),
            (true, false)
        );
    }
}
