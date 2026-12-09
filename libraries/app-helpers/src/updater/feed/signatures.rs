// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Canonical JSON and threshold verification for the supported TUF Ed25519 profile.

use alloc::collections::BTreeSet;
use core::fmt;
use irox_cryptids::ed25519::Ed25519PublicKey;
use irox_cryptids::x25519::ED25519_ORDER;
use irox_tools::hash::SHA256;
use irox_tools::hex::{to_hex_str_lower, try_from_hex_str};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::io::{self, ErrorKind};

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

// serde_json::Value normally accepts duplicate object members, retaining only
// the last. Reject them at *every* depth before interpreting signed metadata.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueVisitor)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Unique;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("canonicalizable JSON with unique keys and integer numbers")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
        Ok(Unique(Value::Null))
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Unique, A::Error> {
        let mut values = Vec::new();
        while let Some(Unique(value)) = seq.next_element()? {
            values.push(value);
        }
        Ok(Unique(Value::Array(values)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Unique, A::Error> {
        let mut values = Map::new();
        while let Some((key, Unique(value))) = object.next_entry::<String, Unique>()? {
            if values.insert(key, value).is_some() {
                return Err(de::Error::custom("duplicate JSON key"));
            }
        }
        Ok(Unique(Value::Object(values)))
    }
}

pub(super) fn parse(bytes: &[u8]) -> io::Result<Value> {
    Ok(serde_json::from_slice::<Unique>(bytes)?.0)
}

/// TUF's OLPC encoding, with lexically ordered keys and UTF-8 strings. This
/// client rejects control characters in signed strings to keep its profile
/// compatible with ordinary JSON encoders as well as OLPC canonical JSON.
pub(super) fn canonical(value: &Value) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    encode(value, &mut output)?;
    Ok(output)
}

fn string(value: &str, out: &mut Vec<u8>) -> io::Result<()> {
    if value.chars().any(char::is_control) {
        return Err(invalid("control character in TUF metadata"));
    }
    serde_json::to_writer(out, value)?;
    Ok(())
}

fn encode(value: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    match value {
        Value::Object(object) => {
            out.push(b'{');
            let mut fields: Vec<_> = object.iter().collect();
            fields.sort_unstable_by_key(|(key, _)| *key);
            for (index, (key, field)) in fields.into_iter().enumerate() {
                if index != 0 {
                    out.push(b',');
                }
                string(key, out)?;
                out.push(b':');
                encode(field, out)?;
            }
            out.push(b'}');
        }
        Value::Array(array) => {
            out.push(b'[');
            for (index, item) in array.iter().enumerate() {
                if index != 0 {
                    out.push(b',');
                }
                encode(item, out)?;
            }
            out.push(b']');
        }
        Value::String(s) => string(s, out)?,
        Value::Number(n) if n.is_f64() => return Err(invalid("nonintegral TUF number")),
        _ => serde_json::to_writer(out, value)?,
    }
    Ok(())
}

fn decode_hex<const N: usize>(s: Option<&str>) -> io::Result<[u8; N]> {
    let s = s.ok_or_else(|| invalid("missing TUF key or signature"))?;
    if s.len() != 2 * N || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("invalid TUF hexadecimal field"));
    }
    try_from_hex_str(s).map_err(|_| invalid("invalid TUF hexadecimal field"))
}

fn trusted_key(keys: &Map<String, Value>, id: &str) -> io::Result<Ed25519PublicKey> {
    let key = keys
        .get(id)
        .ok_or_else(|| invalid("unknown authorized TUF key"))?;
    if key.get("keytype").and_then(Value::as_str) != Some("ed25519")
        || key.get("scheme").and_then(Value::as_str) != Some("ed25519")
    {
        return Err(invalid("unsupported TUF signing algorithm"));
    }
    if to_hex_str_lower(&SHA256::new().hash(&canonical(key)?)) != id {
        return Err(invalid("TUF public key ID mismatch"));
    }
    let raw = decode_hex::<32>(
        key.get("keyval")
            .and_then(|v| v.get("public"))
            .and_then(Value::as_str),
    )?;
    Ed25519PublicKey::from_bytes(&raw).map_err(|_| invalid("invalid Ed25519 public key"))
}

pub(super) fn validate_root(root: &Value) -> io::Result<()> {
    let keys = root
        .get("keys")
        .and_then(Value::as_object)
        .filter(|k| !k.is_empty() && k.len() <= 256)
        .ok_or_else(|| invalid("invalid TUF key map"))?;
    for role in ["root", "timestamp", "snapshot", "targets"] {
        let rule = root
            .get("roles")
            .and_then(|v| v.get(role))
            .ok_or_else(|| invalid("missing TUF role"))?;
        let ids = rule
            .get("keyids")
            .and_then(Value::as_array)
            .filter(|v| v.len() <= 64)
            .ok_or_else(|| invalid("invalid TUF key IDs"))?;
        let mut distinct = BTreeSet::new();
        for value in ids {
            let key = trusted_key(
                keys,
                value
                    .as_str()
                    .ok_or_else(|| invalid("invalid TUF key ID"))?,
            )?;
            if !distinct.insert(*key.as_ref()) {
                return Err(invalid("repeated public key in TUF role"));
            }
        }
        if !rule
            .get("threshold")
            .and_then(Value::as_u64)
            .is_some_and(|t| t > 0 && t <= distinct.len() as u64)
        {
            return Err(invalid("unachievable TUF signature threshold"));
        }
    }
    Ok(())
}

pub(super) fn verify(root: &Value, envelope: &Value, role: &str) -> io::Result<()> {
    let rule = root
        .get("roles")
        .and_then(|roles| roles.get(role))
        .ok_or_else(|| invalid("missing trusted TUF role"))?;
    let keys = root
        .get("keys")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("missing TUF keys"))?;
    let authorized = rule
        .get("keyids")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("missing authorized TUF key IDs"))?;
    let threshold = rule
        .get("threshold")
        .and_then(Value::as_u64)
        .filter(|t| *t != 0 && *t <= authorized.len() as u64)
        .ok_or_else(|| invalid("invalid TUF role threshold"))?;
    let signatures = envelope
        .get("signatures")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("missing TUF signatures"))?;
    // Keep verification work bounded even for an untrusted next-root file.
    if authorized.len() > 64 || signatures.len() > 64 {
        return Err(invalid("TUF key/signature count exceeds supported limit"));
    }
    let signed = canonical(
        envelope
            .get("signed")
            .ok_or_else(|| invalid("missing TUF signed body"))?,
    )?;
    let mut verified = BTreeSet::new();
    let mut seen_ids = BTreeSet::new();
    for entry in signatures {
        let id = entry
            .get("keyid")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("missing TUF signature key ID"))?;
        if !seen_ids.insert(id) {
            return Err(invalid("duplicate TUF signature key ID"));
        }
        if !authorized.iter().any(|v| v.as_str() == Some(id)) {
            continue;
        }
        let public = trusted_key(keys, id)?;
        let signature = decode_hex::<64>(entry.get("sig").and_then(Value::as_str))?;
        let (_, s) = signature.split_at(32);
        if s.iter().rev().cmp(ED25519_ORDER.iter().rev()).is_lt()
            && public.verify_signed_message(&signed, &signature).is_ok()
        {
            verified.insert(*public.as_ref());
        }
    }
    if verified.len() as u64 >= threshold {
        Ok(())
    } else {
        Err(invalid("TUF signature threshold not met"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_data_is_sorted_and_unambiguous() {
        assert_eq!(
            canonical(&parse(br#"{ "b": [2, true], "a": "x\\" }"#).unwrap()).unwrap(),
            br#"{"a":"x\\","b":[2,true]}"#
        );
        assert!(
            parse(br#"{"outer":{"a":1,"a":2}}"#).is_err(),
            "duplicate nested field"
        );
        assert!(parse(br#"{"n":1.5}"#).is_err(), "fractional number");
        assert!(
            canonical(&parse(br#""\n""#).unwrap()).is_err(),
            "control characters outside profile"
        );
    }
}
