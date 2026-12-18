// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

#[cfg(test)]
mod tests {
    use irox_tools::hash::Hasher;
    use irox_tools::hex;
    use irox_winpe::authenticode::{
        read_certificate_data, verify_authenticode_signatures, ValidSignature,
    };
    use irox_winpe::{load_authenticode_hash, PEFile};
    use std::fs::File;

    #[test]
    fn test_hello() {
        let mut f = File::open("tests/hello-world.exe").unwrap();

        let pe = PEFile::parse_from(&mut f).unwrap();
        println!("{pe:#?}");

        read_certificate_data(&mut f, &pe).unwrap();
    }

    #[test]
    fn test_authenticode1() {
        let mut hasher = Hasher::SHA256(Default::default());

        let mut f = File::open("tests/hello-world.exe").unwrap();

        let pe = PEFile::parse_from(&mut f).unwrap();
        load_authenticode_hash(&mut f, &pe, &mut hasher).unwrap();

        let hash = hasher.finish();
        let h = irox_tools::hex::to_hex_str_upper(&hash);
        println!("{h}");

        let exp = hex!("F343CF121CCC948171ADBC05A248CB6C7CCE88874DF7A600C85934393617D898");
        let hash = hash.as_ref();
        let exp = exp.as_ref();
        assert_eq!(hash, exp);
    }

    #[test]
    fn test_authenticode2() {
        let sigs = verify_authenticode_signatures("tests/hello-world.exe").unwrap();

        assert_eq!(
            vec![ValidSignature {
                signer_sha1_fingerprint: hex!("C976A0187D9778277AA0118F8873EFD9920DC389"),
                signer_sha256_fingerprint: hex!(
                    "57141449D2A328A802638C3F981D5BA9C98A6645E417AE8E8D9FF1D8249D722C"
                ),
            }],
            sigs
        );
    }

    const PUBLISHER: [u8; 32] =
        hex!("57141449D2A328A802638C3F981D5BA9C98A6645E417AE8E8D9FF1D8249D722C");

    #[test]
    fn parser_starts_at_current_stream_position() {
        use std::io::{Seek, SeekFrom};
        let mut prefixed = vec![0x42; 32];
        prefixed.extend_from_slice(include_bytes!("hello-world.exe"));
        let image = with_file(&prefixed, |f| {
            f.seek(SeekFrom::Start(32)).unwrap();
            PEFile::parse_from(f).unwrap()
        });
        assert_eq!(image.coff_header.machine, 0x8664);
    }

    #[test]
    fn publisher_must_be_the_verified_leaf() {
        use irox_winpe::authenticode::verify_pinned_authenticode_file;
        let mut f = File::open("tests/hello-world.exe").unwrap();
        verify_pinned_authenticode_file(&mut f, &[PUBLISHER]).unwrap();
        assert!(verify_pinned_authenticode_file(&mut f, &[[0; 32]]).is_err());
        assert!(verify_pinned_authenticode_file(&mut f, &[]).is_err());
    }

    fn with_file<T, F: FnOnce(&mut File) -> T>(bytes: &[u8], check: F) -> T {
        use core::sync::atomic::{AtomicUsize, Ordering};
        use std::io::{Seek, Write};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "irox-winpe-{}-{}.exe",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(bytes).unwrap();
        file.rewind().unwrap();
        let result = check(&mut file);
        drop(file);
        std::fs::remove_file(path).unwrap();
        result
    }

    #[test]
    #[expect(
        clippy::indexing_slicing,
        reason = "edit specific fields in the fixed test fixture"
    )]
    fn rejects_modified_or_malformed_signed_images() {
        use irox_winpe::authenticode::verify_pinned_authenticode_file;
        let original = include_bytes!("hello-world.exe");
        let mut altered = original.to_vec();
        let pe_offset = u32::from_le_bytes(original[60..64].try_into().unwrap()) as usize;
        let certificate_entry = pe_offset + 24 + 112 + 4 * 8;
        let table = u32::from_le_bytes(
            original[certificate_entry..certificate_entry + 4]
                .try_into()
                .unwrap(),
        ) as usize;
        let verify =
            |bytes: &[u8]| with_file(bytes, |f| verify_pinned_authenticode_file(f, &[PUBLISHER]));

        altered[0x600] ^= 1;
        assert!(verify(&altered).is_err());
        altered.copy_from_slice(original);
        altered[60..64].fill(0);
        assert!(verify(&altered).is_err());
        altered.copy_from_slice(original);
        altered[certificate_entry + 4..certificate_entry + 8].fill(0xff);
        assert!(verify(&altered).is_err());
        altered.copy_from_slice(original);
        altered[table..table + 4].copy_from_slice(&7u32.to_le_bytes());
        assert!(verify(&altered).is_err());
        altered.copy_from_slice(original);
        // Flip a bit in the existing signer's ECDSA signature; its certificate remains present.
        let signature_bytes = hex!("163648A2EA4F9AEDC3827542410D8211");
        let index = original
            .windows(signature_bytes.len())
            .position(|w| w == signature_bytes)
            .unwrap();
        altered[index] ^= 1;
        assert!(verify(&altered).is_err());
        assert!(verify(&original[..70]).is_err());
    }

    #[test]
    #[expect(
        clippy::indexing_slicing,
        reason = "populate fixed offsets in the synthetic PE32 layout"
    )]
    fn hashes_pe32_with_signed_overlay_before_certificate() {
        use irox_tools::hash::SHA256;
        let mut bytes = vec![0u8; 0x608];
        bytes[0..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&0x14cu16.to_le_bytes());
        bytes[70..72].copy_from_slice(&1u16.to_le_bytes());
        bytes[84..86].copy_from_slice(&224u16.to_le_bytes());
        let op = 88;
        bytes[op..op + 2].copy_from_slice(&0x10bu16.to_le_bytes());
        bytes[op + 60..op + 64].copy_from_slice(&0x200u32.to_le_bytes());
        bytes[op + 92..op + 96].copy_from_slice(&16u32.to_le_bytes());
        let entry = op + 96 + 32;
        bytes[entry..entry + 4].copy_from_slice(&0x600u32.to_le_bytes());
        bytes[entry + 4..entry + 8].copy_from_slice(&8u32.to_le_bytes());
        let section = op + 224;
        bytes[section + 16..section + 20].copy_from_slice(&512u32.to_le_bytes());
        bytes[section + 20..section + 24].copy_from_slice(&512u32.to_le_bytes());
        bytes[0x400..0x600].fill(0xfa);
        let expected = SHA256::new().hash(
            &[
                &bytes[..op + 64],
                &bytes[op + 68..entry],
                &bytes[entry + 8..0x600],
            ]
            .concat(),
        );
        let image_hash = |file: &mut File| {
            let pe = PEFile::parse_from(file).unwrap();
            let mut hash = Hasher::SHA256(SHA256::new());
            load_authenticode_hash(file, &pe, &mut hash).unwrap();
            hash.finish()
        };
        assert_eq!(with_file(&bytes, image_hash).as_ref(), expected);
        // Before signing, the empty certificate directory leaves the whole
        // overlay in the image digest. Signature verification still rejects it.
        bytes.truncate(0x600);
        bytes[entry..entry + 8].fill(0);
        assert_eq!(with_file(&bytes, image_hash).as_ref(), expected);
        assert!(with_file(&bytes, |f| {
            irox_winpe::authenticode::verify_pinned_authenticode_file(f, &[PUBLISHER])
        })
        .is_err());
    }
}
