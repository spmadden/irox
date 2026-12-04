// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

#[cfg(test)]
mod tests {
    use irox_openpgp::release::verify_pinned_release;
    use irox_time::epoch::{UnixTimestamp, GPS_EPOCH};
    use irox_time::Duration;
    use irox_tools::hex;
    use std::io;

    // GnuPG generated this disposable v4 Ed25519 primary on 2025-01-01 with two years
    // of validity. The binary signature was issued on 2025-02-01 and expires in 30 days.
    const CERTIFICATE: &[u8] = include_bytes!("release/signing-key.pgp");
    const SIGNATURE: &[u8] = include_bytes!("release/signed.bin.sig");
    const TEXT: &[u8] = include_bytes!("release/text.sig");
    const REVOCATION: &[u8] = include_bytes!("release/revocation.pgp");
    const PIN: [u8; 20] = hex!("4009DA6D1275743B747D2ECBF632E79CF053CEF6");
    const DATA: &[u8] = b"executable\x00\x01\r\n";
    const FEB_2025: UnixTimestamp = UnixTimestamp::from_seconds(1_738_454_401);

    #[test]
    fn accepts_gnupg_binary_signature_from_pinned_certified_primary() -> io::Result<()> {
        verify_pinned_release(CERTIFICATE, &[PIN], SIGNATURE, DATA, FEB_2025)
    }

    #[test]
    fn rejects_unauthorized_revoked_and_altered_certificates() {
        let mut revoked = CERTIFICATE.to_vec();
        revoked.extend_from_slice(REVOCATION);
        assert!(verify_pinned_release(&revoked, &[PIN], SIGNATURE, DATA, FEB_2025).is_err());
        assert!(verify_pinned_release(CERTIFICATE, &[[0; 20]], SIGNATURE, DATA, FEB_2025).is_err());
        let mut altered = CERTIFICATE.to_vec();
        *altered.last_mut().unwrap() ^= 1;
        assert!(verify_pinned_release(&altered, &[PIN], SIGNATURE, DATA, FEB_2025).is_err());
    }

    #[test]
    fn rejects_wrong_bytes_and_malformed_signatures() {
        assert!(
            verify_pinned_release(CERTIFICATE, &[PIN], SIGNATURE, &b"changed"[..], FEB_2025)
                .is_err()
        );
        assert!(verify_pinned_release(CERTIFICATE, &[PIN], TEXT, DATA, FEB_2025).is_err());
        let mut truncated = SIGNATURE;
        while let Some((_, shorter)) = truncated.split_last() {
            assert!(verify_pinned_release(CERTIFICATE, &[PIN], shorter, DATA, FEB_2025).is_err());
            truncated = shorter;
        }
        for bytes in [
            &b"\x8b"[..],
            &b"\xc2\xff\xff\xff\xff\xff"[..],
            &b"\xc2\xe0"[..],
            &b"\xc2\x07\x04\x00\x16\x0a\x00\x01\x00"[..],
        ] {
            assert!(verify_pinned_release(CERTIFICATE, &[PIN], bytes, DATA, FEB_2025).is_err());
        }
    }

    #[test]
    fn signature_is_valid_from_creation_until_expiration() {
        let created = UnixTimestamp::from_seconds(1_738_368_000);
        let expires = UnixTimestamp::from_seconds(1_740_960_000);
        let half_second = Duration::from_millis(500);
        assert!(
            verify_pinned_release(CERTIFICATE, &[PIN], SIGNATURE, DATA, created - half_second)
                .is_err()
        );
        assert!(verify_pinned_release(CERTIFICATE, &[PIN], SIGNATURE, DATA, created).is_ok());
        assert!(
            verify_pinned_release(CERTIFICATE, &[PIN], SIGNATURE, DATA, expires - half_second)
                .is_ok()
        );
        assert!(verify_pinned_release(CERTIFICATE, &[PIN], SIGNATURE, DATA, expires).is_err());
    }

    #[test]
    fn key_expiration_also_ends_acceptance_of_unexpired_signatures() {
        let no_expiry = include_bytes!("release/no-expiry.sig");
        let expires = UnixTimestamp::from_seconds(1_798_761_600);
        let last_half_second = expires - Duration::from_millis(500);
        assert!(
            verify_pinned_release(CERTIFICATE, &[PIN], no_expiry, DATA, last_half_second).is_ok()
        );
        assert!(verify_pinned_release(CERTIFICATE, &[PIN], no_expiry, DATA, expires).is_err());
    }

    #[test]
    fn rejects_invalid_acceptance_clocks() {
        // The public constructor permits a different runtime epoch with the Unix marker type.
        for invalid in [
            UnixTimestamp::new(GPS_EPOCH, FEB_2025.get_offset()),
            UnixTimestamp::from_seconds_f64(-0.5),
            UnixTimestamp::from_seconds_f64(f64::NAN),
            UnixTimestamp::from_seconds_f64(f64::INFINITY),
            UnixTimestamp::from_seconds_f64(f64::NEG_INFINITY),
        ] {
            assert!(verify_pinned_release(CERTIFICATE, &[PIN], SIGNATURE, DATA, invalid).is_err());
        }
    }

    #[test]
    fn rejects_unknown_critical_fields() {
        // Replace the critical 30-day signature-expiration field with an unsupported critical field.
        let mut unknown = SIGNATURE.to_vec();
        *unknown.iter_mut().find(|tag| **tag == 0x83).unwrap() = 0xbe;
        let err = verify_pinned_release(CERTIFICATE, &[PIN], &unknown, DATA, FEB_2025).unwrap_err();
        assert_eq!(err.to_string(), "unknown critical release signature field");
    }
}
