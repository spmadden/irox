// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Detached signatures for applications that provision dedicated GnuPG v4 Ed25519 release keys.
//!
//! The pinned binary keyring consists of primary public key, user ID and positive
//! self-certification triples. Extra packets (including revocations, additional bindings and
//! subkeys) invalidate the keyring. Provision updated minimal certificates and independently
//! authorized fingerprints together. This profile does not perform online key discovery.

use crate::packets::{read_subpktlen, PubKeyPacket};
use crate::types::{ECC_Curve, HashAlgorithm};
use irox_bits::Bits;
use irox_cryptids::{ed25519::Ed25519PublicKey, x25519::ED25519_ORDER};
use irox_time::epoch::{UnixTimestamp, UNIX_EPOCH};
use irox_time::Duration;
use irox_tools::hash::Hasher;
use std::io::{self, Read};

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn take<'a>(input: &mut &'a [u8], length: usize) -> io::Result<&'a [u8]> {
    input
        .split_off(..length)
        .ok_or_else(|| invalid("truncated OpenPGP field"))
}

/// Slice the packet without allocating from packet-controlled lengths. Only definite
/// lengths are meaningful for these small key and signature packets.
fn packet<'a>(input: &mut &'a [u8], expected_tag: u8) -> io::Result<&'a [u8]> {
    let header = input.read_u8()?;
    let (tag, length) = match header >> 6 {
        2 => {
            let length = match header & 3 {
                0 => u32::from(input.read_u8()?),
                1 => u32::from(input.read_be_u16()?),
                2 => input.read_be_u32()?,
                _ => return Err(invalid("indeterminate OpenPGP packet length")),
            };
            ((header >> 2) & 15, length)
        }
        3 => {
            let length = match input.read_u8()? {
                first @ 0..=191 => u32::from(first),
                first @ 192..=223 => {
                    (u32::from(first) - 192) * 256 + u32::from(input.read_u8()?) + 192
                }
                255 => input.read_be_u32()?,
                _ => return Err(invalid("partial OpenPGP packet length")),
            };
            (header & 63, length)
        }
        _ => return Err(invalid("invalid OpenPGP packet header")),
    };
    if tag != expected_tag {
        return Err(invalid(
            "unexpected OpenPGP packet in release signing profile",
        ));
    }
    take(input, length as usize)
}

fn fixed_mpi(input: &mut &[u8]) -> io::Result<[u8; 32]> {
    let bits = input.read_be_u16()?;
    if !(1..=256).contains(&bits) {
        return Err(invalid("invalid Ed25519 signature MPI length"));
    }
    let bytes = take(input, usize::from(bits.div_ceil(8)))?;
    let mut result = [0u8; 32];
    let Some((&first, _)) = bytes.split_first() else {
        return Err(invalid("empty Ed25519 MPI"));
    };
    if first == 0 || bits as usize != bytes.len() * 8 - first.leading_zeros() as usize {
        return Err(invalid("non-canonical Ed25519 signature MPI"));
    }
    // GnuPG stores native signature octets as MPIs and omits leading zero octets.
    result
        .get_mut(32 - bytes.len()..)
        .ok_or_else(|| invalid("oversized Ed25519 MPI"))?
        .copy_from_slice(bytes);
    Ok(result)
}

struct Signature<'a> {
    algorithm: HashAlgorithm,
    hashed: &'a [u8],
    prefix: &'a [u8],
    signer: [u8; 20],
    created: UnixTimestamp,
    expires_after: Option<Duration>,
    key_expires_after: Option<Duration>,
    flags: Option<u8>,
    ed25519: [u8; 64],
}

fn time_offset(data: &[u8]) -> io::Result<Duration> {
    let seconds = u32::from_be_bytes(
        data.try_into()
            .map_err(|_| invalid("invalid OpenPGP time"))?,
    );
    Ok(Duration::from_seconds(u64::from(seconds)))
}

impl<'a> Signature<'a> {
    fn parse(body: &'a [u8], expected_type: u8) -> io::Result<Self> {
        let mut input = body;
        if take(&mut input, 3)? != [4, expected_type, 22] {
            return Err(invalid("expected v4 legacy Ed25519 release signature"));
        }
        let algorithm = match input.read_u8()? {
            8 => HashAlgorithm::SHA256,
            9 => HashAlgorithm::SHA384,
            10 => HashAlgorithm::SHA512,
            _ => {
                return Err(invalid(
                    "release signatures require SHA-256, SHA-384 or SHA-512",
                ))
            }
        };
        let signed_len = usize::from(input.read_be_u16()?);
        let mut metadata = take(&mut input, signed_len)?;
        let hashed = body
            .get(..6 + signed_len)
            .ok_or_else(|| invalid("truncated OpenPGP signature header"))?;
        let mut created = None;
        let mut signer = None;
        let mut expires_after = None;
        let mut key_expires_after = None;
        let mut flags = None;
        while !metadata.is_empty() {
            let length = read_subpktlen(&mut metadata)?;
            let field = take(&mut metadata, length as usize)?;
            let (kind, value) = field
                .split_first()
                .ok_or_else(|| invalid("empty OpenPGP subpacket"))?;
            match kind & 0x7f {
                2 if created.is_none() => {
                    created = Some(UnixTimestamp::from_offset(time_offset(value)?))
                }
                3 if expires_after.is_none() => expires_after = Some(time_offset(value)?),
                33 if signer.is_none() => {
                    signer = Some(
                        value
                            .strip_prefix(&[4])
                            .ok_or_else(|| invalid("expected a v4 issuer fingerprint"))?
                            .try_into()
                            .map_err(|_| invalid("invalid issuer fingerprint"))?,
                    );
                }
                9 if expected_type == 0x13 && key_expires_after.is_none() => {
                    key_expires_after = Some(time_offset(value)?)
                }
                27 if expected_type == 0x13 && flags.is_none() && value.len() == 1 => {
                    flags = value.first().copied()
                }
                // Reject malformed or ambiguous fields, and unsupported authority delegation.
                2 | 3 | 9 | 12 | 27 | 33 | 38 => {
                    return Err(invalid("invalid release signature policy field"))
                }
                _ if kind & 0x80 != 0 => {
                    return Err(invalid("unknown critical release signature field"))
                }
                _ => {}
            }
        }
        let unsigned_len = usize::from(input.read_be_u16()?);
        // The issuer key ID hint is optional. Nothing unhashed may affect acceptance.
        let mut unsigned = take(&mut input, unsigned_len)?;
        if !unsigned.is_empty() {
            let length = read_subpktlen(&mut unsigned)?;
            let issuer = take(&mut unsigned, length as usize)?;
            if issuer.len() != 9 || issuer.first() != Some(&16) || !unsigned.is_empty() {
                return Err(invalid("unsupported unhashed release signature field"));
            }
        }
        let prefix = take(&mut input, 2)?;
        let r = fixed_mpi(&mut input)?;
        let s = fixed_mpi(&mut input)?;
        if !input.is_empty() || s.iter().rev().cmp(ED25519_ORDER.iter().rev()).is_ge() {
            return Err(invalid("non-canonical Ed25519 signature"));
        }
        let mut ed25519 = [0u8; 64];
        ed25519[..32].copy_from_slice(&r);
        ed25519[32..].copy_from_slice(&s);
        Ok(Self {
            algorithm,
            hashed,
            prefix,
            created: created.ok_or_else(|| invalid("missing signed creation time"))?,
            signer: signer.ok_or_else(|| invalid("missing signed issuer fingerprint"))?,
            expires_after,
            key_expires_after,
            flags,
            ed25519,
        })
    }

    fn verify(&self, mut digest: Hasher, key: &Ed25519PublicKey) -> io::Result<()> {
        digest.write(self.hashed);
        digest.write(&[4, 255]);
        digest.write(&(self.hashed.len() as u32).to_be_bytes());
        let hash = digest.finish();
        if !hash.starts_with(self.prefix) {
            return Err(invalid("OpenPGP digest prefix mismatch"));
        }
        key.verify_signed_message(&hash, &self.ed25519)
            .map_err(|_| invalid("invalid OpenPGP signature"))
    }
}

fn expired(start: UnixTimestamp, lifetime: Option<Duration>, now: UnixTimestamp) -> bool {
    lifetime
        .is_some_and(|duration| duration != Duration::from_seconds(0) && start + duration <= now)
}

/// Verify a binary detached signature over exact bytes with a pinned GnuPG v4 legacy
/// Ed25519 primary key. `now` is the acceptance time, a finite instant on or after the Unix epoch.
/// A signature is valid from its creation up to, but excluding, its expiration.
/// The key must carry an authenticated signing flag and be valid both when signing and now.
pub fn verify_pinned_release<R: Read>(
    mut certificates: &[u8],
    fingerprints: &[[u8; 20]],
    mut signature: &[u8],
    mut data: R,
    now: UnixTimestamp,
) -> io::Result<()> {
    let offset = now.get_offset();
    let seconds = offset.as_seconds_f64();
    if now.get_epoch() != UNIX_EPOCH || !seconds.is_finite() || seconds < 0.0 {
        return Err(invalid("invalid OpenPGP verification time"));
    }
    // V4 creation and expiry boundaries are whole Unix seconds.
    let now = UnixTimestamp::from_offset(Duration::from_seconds(offset.as_seconds()));
    if signature.len() > 65536 || certificates.len() > 1024 * 1024 {
        return Err(invalid("oversized OpenPGP release signing material"));
    }
    let sig = Signature::parse(packet(&mut signature, 2)?, 0)?;
    if !signature.is_empty()
        || !fingerprints.contains(&sig.signer)
        || sig.created > now
        || expired(sig.created, sig.expires_after, now)
    {
        return Err(invalid(
            "unauthorized, expired or future OpenPGP release signature",
        ));
    }
    let mut key = None;
    while !certificates.is_empty() {
        let public = packet(&mut certificates, 6)?;
        let uid = packet(&mut certificates, 13)?;
        let binding = Signature::parse(packet(&mut certificates, 2)?, 0x13)?;
        // Validate the *complete* local keyring before accepting a key. An appended
        // revocation or unsupported subkey can never be skipped after an earlier match.
        let mut encoded = public;
        if encoded.read_u8()? != 4 {
            return Err(invalid("expected a v4 release key"));
        }
        let created = UnixTimestamp::from_seconds(encoded.read_be_u32()?);
        let oid = ECC_Curve::Ed25519Legacy.get_oid();
        if encoded.read_u8()? != 22
            || usize::from(encoded.read_u8()?) != oid.len()
            || take(&mut encoded, oid.len())? != oid
            || encoded.read_be_u16()? != 263
            || encoded.read_u8()? != 0x40
            || encoded.len() != 32
            || uid.is_empty()
        {
            return Err(invalid("invalid legacy Ed25519 release key"));
        }
        let fp = PubKeyPacket::try_from(public)?.get_fingerprint();
        if fp != binding.signer {
            return Err(invalid("release certificate is not self-certified"));
        }
        if fp != sig.signer {
            continue;
        }
        if key.is_some()
            || binding.flags.is_none_or(|flags| flags & 2 == 0)
            || created > binding.created
            || binding.created > sig.created
            || expired(created, binding.key_expires_after, now)
            || expired(binding.created, binding.expires_after, now)
        {
            return Err(invalid("release signing key is unauthorized or expired"));
        }
        let verifying = Ed25519PublicKey::try_from(encoded)
            .map_err(|_| invalid("invalid Ed25519 release key"))?;
        let mut digest = binding.algorithm.into_hasher()?;
        digest.write(&[0x99]);
        digest.write(&(public.len() as u16).to_be_bytes());
        digest.write(public);
        digest.write(&[0xb4]);
        digest.write(&(uid.len() as u32).to_be_bytes());
        digest.write(uid);
        binding.verify(digest, &verifying)?;
        key = Some(verifying);
    }
    let key = key.ok_or_else(|| invalid("pinned signing certificate missing"))?;
    let mut digest = sig.algorithm.into_hasher()?;
    let mut buffer = [0u8; 8192];
    loop {
        let n = data.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.write(
            buffer
                .get(..n)
                .ok_or_else(|| invalid("invalid read byte count"))?,
        );
    }
    sig.verify(digest, &key)
}
