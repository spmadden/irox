// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! TUF v1 profile for static desktop releases. The four top-level roles use
//! Ed25519 and canonical JSON. Every referenced metadata file and target must
//! carry its exact byte length and SHA-256. Delegated targets are unsupported.

mod signatures;

use super::store::{acquire_lock, check_file_if_present, private_root, replace_file};
use alloc::sync::Arc;
use core::time::Duration;
use irox_time::datetime::UTCDateTime;
use irox_time::epoch::UnixTimestamp;
use irox_tools::hash::SHA256;
use irox_tools::hex::{to_hex_str_lower, try_from_hex_str};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

const ROOT_LIMIT: u64 = 1024 * 1024;
const METADATA_LIMIT: u64 = 10 * 1024 * 1024;
const DESCRIPTOR_LIMIT: u64 = 64 * 1024;
const SIGNATURE_LIMIT: u64 = 64 * 1024;
const CHECKPOINT_LIMIT: u64 = 4 * 1024 * 1024;
const LAUNCHER_PROTOCOL: u32 = 1;
const MAX_ROOT_ROTATIONS: u32 = 32;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn component(value: &str) -> bool {
    value.len() <= 128
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

fn target_name(value: &str) -> io::Result<&str> {
    if value.len() > 1024 || !value.split('/').all(component) {
        return Err(invalid("invalid update target name"));
    }
    Ok(value)
}

pub(super) fn base_directory(raw: &str) -> io::Result<Url> {
    let mut url = Url::parse(raw).map_err(io::Error::other)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid(
            "update base must be an HTTPS directory URL without credentials, query or fragment",
        ));
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|()| invalid("invalid HTTPS directory"))?
            .push("");
    }
    Ok(url)
}

fn now() -> io::Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs())
}

fn expires(role: &Value) -> io::Result<u64> {
    let raw = role
        .get("expires")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing TUF expiry"))?;
    // TUF v1 uses UTC to whole seconds, YYYY-MM-DDTHH:MM:SSZ. Check the
    // shape before calling the general-purpose IROX ISO8601 parser.
    if raw.len() != 20
        || !raw.bytes().zip(b"dddd-dd-ddTdd:dd:ddZ").all(|(c, &shape)| {
            if shape == b'd' {
                c.is_ascii_digit()
            } else {
                c == shape
            }
        })
        || raw.get(8..10) == Some("00")
        || raw.get(5..7) == Some("00")
    {
        return Err(invalid("invalid TUF UTC expiry"));
    }
    let date = UTCDateTime::try_from_iso8601(raw).map_err(|_| invalid("invalid TUF date"))?;
    if date.get_date().year() < 1970 || date.format_iso8601_extended() != raw {
        return Err(invalid("invalid or expired TUF date"));
    }
    Ok(UnixTimestamp::from(date).get_offset().as_seconds())
}

fn version(signed: &Value) -> io::Result<u64> {
    signed
        .get("version")
        .and_then(Value::as_u64)
        .filter(|v| *v > 0)
        .ok_or_else(|| invalid("invalid TUF role version"))
}

fn body<'a>(envelope: &'a Value, role: &str) -> io::Result<&'a Value> {
    let signed = envelope
        .get("signed")
        .ok_or_else(|| invalid("missing signed role"))?;
    let spec = signed
        .get("spec_version")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut parts = spec.split('.');
    let numeric = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|c| c.is_ascii_digit())
            && (part.len() == 1 || !part.starts_with('0'))
            && part.parse::<u32>().is_ok()
    };
    let supported = parts.next() == Some("1")
        && parts.next().is_some_and(numeric)
        && parts.next().is_some_and(numeric)
        && parts.next().is_none();
    if signed.get("_type").and_then(Value::as_str) != Some(role) || !supported {
        return Err(invalid("unexpected TUF role type or specification version"));
    }
    version(signed)?;
    Ok(signed)
}

fn root_body(envelope: &Value) -> io::Result<&Value> {
    let root = body(envelope, "root")?;
    if !root
        .get("consistent_snapshot")
        .is_some_and(Value::is_boolean)
    {
        return Err(invalid("invalid TUF consistent_snapshot flag"));
    }
    // Intermediate roots may already be expired; all must be well formed.
    expires(root)?;
    Ok(root)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Target {
    length: u64,
    sha256: [u8; 32],
}

impl Target {
    fn read(value: &Value, limit: u64) -> io::Result<Self> {
        let length = value
            .get("length")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0 && *n <= limit)
            .ok_or_else(|| invalid("missing or out-of-range TUF target length"))?;
        let hash = value
            .pointer("/hashes/sha256")
            .and_then(Value::as_str)
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| invalid("missing or invalid TUF SHA-256 digest"))?;
        Ok(Self {
            length,
            sha256: try_from_hex_str::<32>(hash).map_err(|_| invalid("invalid SHA-256 digest"))?,
        })
    }

    fn check(&self, data: &[u8]) -> io::Result<()> {
        if data.len() as u64 != self.length || SHA256::default().hash(data) != self.sha256 {
            return Err(invalid("TUF digest or length mismatch"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
struct SeenRole {
    version: u64,
    digest: [u8; 32],
    child_version: u64,
}

impl SeenRole {
    fn accept(previous: Option<&Self>, signed: &Value, child_version: u64) -> io::Result<Self> {
        let seen = Self {
            version: version(signed)?,
            digest: SHA256::default().hash(&signatures::canonical(signed)?),
            child_version,
        };
        if previous.is_some_and(|old| {
            seen.version < old.version
                || seen.child_version < old.child_version
                || seen.version == old.version && seen.digest != old.digest
        }) {
            return Err(invalid(
                "TUF role rollback or changed contents at a trusted version",
            ));
        }
        Ok(seen)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    root: Value,
    timestamp: Option<SeenRole>,
    snapshot: Option<SeenRole>,
    targets: Option<SeenRole>,
    last_check: u64,
}

impl Checkpoint {
    fn load(dir: &Path, trusted_root: &[u8], now: u64) -> io::Result<Self> {
        if trusted_root.len() as u64 > ROOT_LIMIT {
            return Err(invalid("bootstrap root exceeds limit"));
        }
        let bootstrap = signatures::parse(trusted_root)?;
        let signed = root_body(&bootstrap)?;
        signatures::validate_root(signed)?;
        signatures::verify(signed, &bootstrap, "root")?;
        let path = dir.join("trusted-metadata.json");
        if !check_file_if_present(&path)? {
            return Ok(Self {
                root: bootstrap,
                timestamp: None,
                snapshot: None,
                targets: None,
                last_check: now,
            });
        }
        let bytes = read_bounded(File::open(&path)?, CHECKPOINT_LIMIT)?;
        let mut saved: Self = serde_json::from_slice(&bytes)?;
        if now < saved.last_check {
            return Err(invalid("update clock moved backward"));
        }
        let cached = root_body(&saved.root)?;
        signatures::validate_root(cached)?;
        signatures::verify(cached, &saved.root, "root")?;
        let cached_version = version(cached)?;
        let supplied_version = version(signed)?;
        if supplied_version > cached_version {
            saved.set_root(bootstrap);
        } else if supplied_version == cached_version && signed != cached {
            return Err(invalid("conflicting trusted roots at the same version"));
        }
        saved.last_check = now;
        Ok(saved)
    }

    fn set_root(&mut self, root: Value) {
        if ["/signed/roles/timestamp", "/signed/roles/snapshot"]
            .into_iter()
            .any(|pointer| self.root.pointer(pointer) != root.pointer(pointer))
        {
            self.timestamp = None;
            self.snapshot = None;
            self.targets = None;
        }
        self.root = root;
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() as u64 > CHECKPOINT_LIMIT {
            return Err(invalid("TUF checkpoint exceeds limit"));
        }
        replace_file(dir, &dir.join("trusted-metadata.json"), |f| {
            f.write_all(&bytes)
        })
    }
}

fn read_bounded<R: Read>(reader: R, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("update object exceeds size limit"));
    }
    Ok(bytes)
}

struct Server {
    agent: ureq::Agent,
    base: Url,
}

impl Server {
    fn open(base: &str) -> io::Result<Self> {
        let base = base_directory(base)?;
        let tls = native_tls::TlsConnector::new().map_err(io::Error::other)?;
        let agent = ureq::AgentBuilder::new()
            .https_only(true)
            .redirects(0)
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .timeout(Duration::from_secs(600))
            .tls_connector(Arc::new(tls))
            .build();
        Ok(Self { agent, base })
    }

    fn get(&self, path: &str) -> io::Result<ureq::Response> {
        let url = self.base.join(path).map_err(io::Error::other)?;
        if url.origin() != self.base.origin() || !url.path().starts_with(self.base.path()) {
            return Err(invalid("update URL escaped repository"));
        }
        match self.agent.get(url.as_str()).call() {
            Ok(response) if response.status() == 200 => Ok(response),
            Ok(_) => Err(invalid("unexpected status or redirect from update server")),
            Err(ureq::Error::Status(404 | 410, _)) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "release file missing",
            )),
            Err(error) => Err(io::Error::other(error)),
        }
    }

    fn metadata(&self, name: &str, limit: u64, target: Option<&Target>) -> io::Result<Value> {
        let size = target.map_or(limit, |meta| meta.length.min(limit));
        let bytes = read_bounded(self.get(&format!("metadata/{name}"))?.into_reader(), size)?;
        if let Some(meta) = target {
            meta.check(&bytes)?;
        }
        signatures::parse(&bytes)
    }

    fn verified_role(
        &self,
        role: &str,
        root: &Value,
        reference: Option<&Value>,
        consistent: bool,
        checked_at: u64,
    ) -> io::Result<Value> {
        let (name, expected) = if let Some(reference) = reference {
            (
                role_name(role, version(reference)?, consistent),
                Some(Target::read(reference, METADATA_LIMIT)?),
            )
        } else {
            (String::from("timestamp.json"), None)
        };
        let limit = if reference.is_some() {
            METADATA_LIMIT
        } else {
            ROOT_LIMIT
        };
        let mut envelope = self.metadata(&name, limit, expected.as_ref())?;
        let signed = body(&envelope, role)?;
        if let Some(reference) = reference {
            if version(reference)? != version(signed)? {
                return Err(invalid(
                    "TUF role version differs from its authenticated parent",
                ));
            }
        }
        signatures::verify(root, &envelope, role)?;
        if checked_at >= expires(signed)? {
            return Err(invalid("TUF metadata is expired"));
        }
        envelope
            .get_mut("signed")
            .map(Value::take)
            .ok_or_else(|| invalid("missing verified TUF role"))
    }

    fn rotate(&self, state: &mut Checkpoint, dir: &Path) -> io::Result<()> {
        for count in 0..=MAX_ROOT_ROTATIONS {
            let old = body(&state.root, "root")?;
            let next = version(old)?
                .checked_add(1)
                .ok_or_else(|| invalid("TUF root version overflow"))?;
            let envelope = match self.metadata(&format!("{next}.root.json"), ROOT_LIMIT, None) {
                Ok(value) => value,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e),
            };
            if count == MAX_ROOT_ROTATIONS {
                return Err(invalid("TUF root rotation limit exceeded; retry refresh"));
            }
            let new = root_body(&envelope)?;
            if version(new)? != next {
                return Err(invalid("nonsequential TUF root rotation"));
            }
            signatures::verify(old, &envelope, "root")?;
            signatures::validate_root(new)?;
            signatures::verify(new, &envelope, "root")?;
            state.set_root(envelope);
            state.save(dir)?;
        }
        Err(invalid("TUF root rotation limit exceeded"))
    }
}

fn child<'a>(signed: &'a Value, name: &str) -> io::Result<&'a Value> {
    let meta = signed
        .get("meta")
        .and_then(Value::as_object)
        .filter(|m| m.len() == 1)
        .ok_or_else(|| invalid("only top-level TUF metadata is supported"))?;
    let reference = meta
        .get(name)
        .ok_or_else(|| invalid("missing required TUF metadata link"))?;
    Target::read(reference, METADATA_LIMIT)?;
    Ok(reference)
}

fn role_name(role: &str, version: u64, consistent: bool) -> String {
    if consistent {
        format!("{version}.{role}.json")
    } else {
        format!("{role}.json")
    }
}

fn target_path(name: &str, meta: &Target, consistent: bool) -> String {
    if !consistent {
        return format!("targets/{name}");
    }
    let hash = to_hex_str_lower(&meta.sha256);
    match name.rsplit_once('/') {
        Some((dir, basename)) => format!("targets/{dir}/{hash}.{basename}"),
        None => format!("targets/{hash}.{name}"),
    }
}

pub(crate) struct Feed {
    server: Server,
    targets: Value,
    consistent: bool,
    expires_at: u64,
    checked_at: u64,
    _lock: File,
}

impl Feed {
    /// Requires the application's out-of-band root and its private, persistent
    /// cache. Each role's high-water mark is committed before its child is read.
    pub(crate) fn open(base_url: &str, trusted_root: &[u8], dir: &Path) -> io::Result<Self> {
        let server = Server::open(base_url)?;
        let dir = private_root(dir)?;
        let lock = acquire_lock(&dir.join("refresh.lock"))?;
        let checked_at = now()?;
        let mut state = Checkpoint::load(&dir, trusted_root, checked_at)?;
        state.save(&dir)?;
        server.rotate(&mut state, &dir)?;
        let root = body(&state.root, "root")?;
        let consistent = root
            .get("consistent_snapshot")
            .and_then(Value::as_bool)
            .ok_or_else(|| invalid("invalid TUF consistent_snapshot flag"))?;
        let root_expiry = expires(root)?;
        if checked_at >= root_expiry {
            return Err(invalid("TUF root is expired"));
        }

        let timestamp = server.verified_role("timestamp", root, None, consistent, checked_at)?;
        let snapshot_ref = child(&timestamp, "snapshot.json")?;
        state.timestamp = Some(SeenRole::accept(
            state.timestamp.as_ref(),
            &timestamp,
            version(snapshot_ref)?,
        )?);
        state.save(&dir)?;

        let snapshot =
            server.verified_role("snapshot", root, Some(snapshot_ref), consistent, checked_at)?;
        let targets_ref = child(&snapshot, "targets.json")?;
        state.snapshot = Some(SeenRole::accept(
            state.snapshot.as_ref(),
            &snapshot,
            version(targets_ref)?,
        )?);
        state.save(&dir)?;

        let targets =
            server.verified_role("targets", root, Some(targets_ref), consistent, checked_at)?;
        if targets.get("delegations").is_some() {
            return Err(invalid("delegated TUF targets are unsupported"));
        }
        if !targets.get("targets").is_some_and(Value::is_object) {
            return Err(invalid("invalid TUF targets map"));
        }
        state.targets = Some(SeenRole::accept(state.targets.as_ref(), &targets, 0)?);
        state.save(&dir)?;

        let expires_at = root_expiry
            .min(expires(&timestamp)?)
            .min(expires(&snapshot)?)
            .min(expires(&targets)?);
        Ok(Self {
            server,
            targets,
            consistent,
            expires_at,
            checked_at,
            _lock: lock,
        })
    }

    fn fresh(&self) -> io::Result<()> {
        let current = now()?;
        if current < self.checked_at || current >= self.expires_at {
            return Err(invalid("TUF metadata expired or clock moved backward"));
        }
        Ok(())
    }

    fn target(&self, name: &str, limit: u64) -> io::Result<Target> {
        let name = target_name(name)?;
        let entry = self
            .targets
            .get("targets")
            .and_then(|targets| targets.get(name))
            .ok_or_else(|| invalid("missing authenticated TUF target"))?;
        Target::read(entry, limit)
    }

    fn small(&self, name: &str, meta: &Target) -> io::Result<Vec<u8>> {
        self.fresh()?;
        let response = self.server.get(&target_path(name, meta, self.consistent))?;
        let bytes = read_bounded(response.into_reader(), meta.length)?;
        meta.check(&bytes)?;
        Ok(bytes)
    }

    pub(crate) fn latest(
        &self,
        app_id: &str,
        channel: &str,
        target: &str,
        max_bytes: u64,
    ) -> io::Result<Candidate> {
        if ![app_id, channel, target].into_iter().all(component) {
            return Err(invalid("invalid release identity"));
        }
        let name = format!("channels/{app_id}/{channel}/{target}/latest.json");
        let meta = self.target(&name, DESCRIPTOR_LIMIT)?;
        let descriptor: Descriptor = serde_json::from_slice(&self.small(&name, &meta)?)?;
        descriptor.validate(app_id, channel, target)?;
        if descriptor.binary == name || descriptor.signature == name {
            return Err(invalid(
                "executable or signature target aliases the release descriptor",
            ));
        }
        let binary = self.target(&descriptor.binary, max_bytes)?;
        let signature = self.target(&descriptor.signature, SIGNATURE_LIMIT)?;
        Ok(Candidate {
            sequence: descriptor.sequence,
            version: descriptor.version,
            length: binary.length,
            sha256: binary.sha256,
            binary: descriptor.binary,
            signature_path: descriptor.signature,
            signature,
        })
    }

    /// Untrusted output is written only to the caller's private staging file.
    /// Caller must discard it on any error and must check the detached signature.
    pub(crate) fn download(&self, release: &Candidate, out: &mut File) -> io::Result<Vec<u8>> {
        let binary = self.target(&release.binary, release.length)?;
        let sig = self.target(&release.signature_path, SIGNATURE_LIMIT)?;
        if binary.length != release.length
            || binary.sha256 != release.sha256
            || sig != release.signature
        {
            return Err(invalid("release changed since discovery"));
        }
        let signature = self.small(&release.signature_path, &sig)?;
        let reader = self
            .server
            .get(&target_path(&release.binary, &binary, self.consistent))?
            .into_reader();
        let mut reader = reader.take(binary.length.saturating_add(1));
        out.set_len(0)?;
        out.rewind()?;
        let mut hash = SHA256::default();
        let mut written = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let count = reader.read(&mut buf)?;
            if count == 0 {
                break;
            }
            written += count as u64;
            if written > binary.length {
                return Err(invalid("executable exceeds signed length"));
            }
            let chunk = buf
                .get(..count)
                .ok_or_else(|| invalid("invalid HTTP read length"))?;
            hash.write(chunk);
            out.write_all(chunk)?;
        }
        if written != binary.length || hash.finish() != binary.sha256 {
            return Err(invalid("executable digest or length mismatch"));
        }
        self.fresh()?;
        out.flush()?;
        out.rewind()?;
        Ok(signature)
    }
}
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub(crate) sequence: u64,
    pub(crate) version: String,
    pub(crate) length: u64,
    pub(crate) sha256: [u8; 32],
    binary: String,
    signature_path: String,
    signature: Target,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    format: u32,
    app_id: String,
    channel: String,
    target: String,
    sequence: u64,
    version: String,
    min_launcher_protocol: u32,
    binary: String,
    signature: String,
}

impl Descriptor {
    fn validate(&self, app_id: &str, channel: &str, target: &str) -> io::Result<()> {
        if self.format != 1 || !(1..=LAUNCHER_PROTOCOL).contains(&self.min_launcher_protocol) {
            return Err(invalid("unsupported release format or launcher protocol"));
        }
        if self.app_id != app_id || self.channel != channel || self.target != target {
            return Err(invalid(
                "release identity does not match the configured app, channel and target",
            ));
        }
        if self.sequence == 0
            || self.version.is_empty()
            || self.version.len() > 128
            || !self.version.bytes().all(|c| c.is_ascii_graphic())
            || self.binary == self.signature
        {
            return Err(invalid(
                "invalid release sequence, version or signature target",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_and_identifiers_are_confined() {
        assert_eq!(
            base_directory("https://example.test/update")
                .unwrap()
                .as_str(),
            "https://example.test/update/"
        );
        for url in [
            "file:///tmp",
            "http://example.test/",
            "https://user@example.test/",
            "https://example.test/?token=q",
        ] {
            assert!(base_directory(url).is_err());
        }
        for path in [
            "../a",
            "dir/../a",
            "dir//a",
            "/a",
            "https://elsewhere/a",
            "dir/a%2fb",
            "dir\\a",
            ".hidden/a",
        ] {
            assert!(target_name(path).is_err());
        }
        assert!(target_name("releases/42-x86_64/app.exe.sig").is_ok());
    }

    #[test]
    fn nested_consistent_targets_preserve_their_directories() {
        let meta = Target {
            length: 42,
            sha256: [0xaa; 32],
        };
        let hash = "aa".repeat(32);
        for dir in ["linux/client", "windows/client"] {
            assert_eq!(
                target_path(&format!("{dir}/app"), &meta, true),
                format!("targets/{dir}/{hash}.app")
            );
        }
    }

    #[test]
    fn expiry_requires_a_valid_utc_calendar_instant() {
        let epoch = serde_json::json!({"expires": "1970-01-01T00:00:01Z"});
        assert_eq!(expires(&epoch).unwrap(), 1);
        let known = serde_json::json!({"expires": "2024-02-29T12:00:00Z"});
        assert_eq!(expires(&known).unwrap(), 1_709_208_000);
        for value in [
            "2026-00-12T00:00:00Z",
            "2026-12-00T00:00:00Z",
            "2026-02-29T01:00:00Z",
            "2026-01-12T25:00:00Z",
            "2026-01-12T00:00:00+00:00",
        ] {
            assert!(expires(&serde_json::json!({"expires":value})).is_err());
        }
    }

    #[test]
    fn role_rejects_rollback_and_equivocation() {
        let current = serde_json::json!({"version":4, "value":"same"});
        let saved = Some(SeenRole::accept(None, &current, 8).unwrap());
        assert_eq!(
            Some(SeenRole::accept(saved.as_ref(), &current, 8).unwrap()),
            saved
        );
        assert!(SeenRole::accept(saved.as_ref(), &serde_json::json!({"version":3}), 8).is_err());
        assert!(SeenRole::accept(
            saved.as_ref(),
            &serde_json::json!({"version":4,"value":"different"}),
            8
        )
        .is_err());
        assert!(SeenRole::accept(saved.as_ref(), &serde_json::json!({"version":5}), 7).is_err());
    }

    #[test]
    fn descriptor_binds_identity_and_protocol() {
        let mut descriptor: Descriptor = serde_json::from_str(r#"{"format":1,"app_id":"app","channel":"beta","target":"x86_64-pc-windows-msvc","min_launcher_protocol":1,"sequence":42,"version":"2.0.0+build.42","binary":"42/app.exe","signature":"42/app.exe.sig"}"#).unwrap();
        let validate = |d: &Descriptor| d.validate("app", "beta", "x86_64-pc-windows-msvc");
        assert!(validate(&descriptor).is_ok());
        assert!(descriptor
            .validate("app", "stable", "x86_64-pc-windows-msvc")
            .is_err());
        descriptor.min_launcher_protocol = 2;
        assert!(validate(&descriptor).is_err());
        descriptor.min_launcher_protocol = 1;
        descriptor.sequence = 0;
        assert!(validate(&descriptor).is_err());
    }
}
