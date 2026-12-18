# SPDX-License-Identifier: MIT
# Copyright 2026 IROX Contributors
"""Exercise the update-desktop example against an ephemeral, signed HTTPS repository.

Run on Linux with Python 3.10+, OpenSSL 3 and GnuPG 2.2+. From the checkout root:

    cargo build -p irox-app-helpers --features desktop-updater --example update-desktop
    python libraries/app-helpers/tests/update_fixtures/exercise.py target/debug/examples/update-desktop
"""

import argparse
import functools
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def run(*args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, **kwargs).stdout


def canonical(value):
    # The fixture's metadata strings contain only printable ASCII. For these
    # values compact sorted JSON is the canonical encoding required by TUF.
    return json.dumps(value, separators=(",", ":"), sort_keys=True, allow_nan=False).encode("ascii")


def file_info(data):
    return {"length": len(data), "hashes": {"sha256": hashlib.sha256(data).hexdigest()}}


class RoleKey:
    def __init__(self, directory, name):
        self.private = directory / f"{name}.key"
        self.public = directory / f"{name}.der"
        self.message = directory / f"{name}.canonical"
        self.signature = directory / f"{name}.sig"
        run("openssl", "genpkey", "-algorithm", "ED25519", "-out", self.private)
        run("openssl", "pkey", "-in", self.private, "-pubout", "-outform", "DER", "-out", self.public)
        der = self.public.read_bytes()
        # RFC 8410 ED25519 SubjectPublicKeyInfo. TUF uses the raw 32 public octets.
        header = bytes.fromhex("302a300506032b6570032100")
        if len(der) != len(header) + 32 or not der.startswith(header):
            raise ValueError("Unexpected OpenSSL Ed25519 SubjectPublicKeyInfo")
        self.key = {"keytype": "ed25519", "scheme": "ed25519", "keyval": {"public": der[len(header):].hex()}}
        self.keyid = hashlib.sha256(canonical(self.key)).hexdigest()

    def sign(self, payload):
        write(self.message, canonical(payload))
        run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", self.private,
            "-in", self.message, "-out", self.signature)
        run("openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
            "-inkey", self.public, "-in", self.message, "-sigfile", self.signature)
        return {"keyid": self.keyid, "sig": self.signature.read_bytes().hex()}


class Repository:
    """Publish the four TUF roles with independent ephemeral test keys."""

    def __init__(self, webroot, trusted_root, target):
        self.webroot = webroot
        self.target = target
        self.expires = datetime.now(timezone.utc) + timedelta(days=1)
        self.keys_dir = trusted_root.parent / "role-keys"
        self.keys_dir.mkdir(mode=0o700)
        self.signers = {role: [RoleKey(self.keys_dir, role)] for role in ("root", "timestamp", "snapshot", "targets")}
        self.signers["targets"].append(RoleKey(self.keys_dir, "second-targets"))
        encoded = self.root_bytes(1)
        write(webroot / "metadata/1.root.json", encoded)
        write(trusted_root, encoded)

    def root_bytes(self, version, previous=()):
        root = self.metadata("root", version)
        root.update(consistent_snapshot=True,
                    keys={key.keyid: key.key for group in self.signers.values() for key in group},
                    roles={role: {"keyids": [key.keyid for key in keys], "threshold": len(keys)}
                           for role, keys in self.signers.items()})
        keys = [*previous, *self.signers["root"]]
        return canonical({"signed": root, "signatures": [key.sign(root) for key in keys]})

    def rotate_root(self):
        previous = self.signers["root"]
        for role in ("root", "timestamp"):
            self.signers[role] = [RoleKey(self.keys_dir, "rotated-" + role)]
        path = self.webroot / "metadata/2.root.json"
        write(path, self.root_bytes(2, previous))
        return path

    def metadata(self, role, version, expires=None):
        return {"_type": role, "spec_version": "1.0.31", "version": version,
                "expires": (expires or self.expires).strftime("%Y-%m-%dT%H:%M:%SZ")}

    def sign(self, metadata, signer_count=None):
        signers = self.signers[metadata["_type"]][:signer_count]
        return canonical({"signed": metadata, "signatures": [key.sign(metadata) for key in signers]})

    def publish(self, payload, signature, version, expired=False, targets_signers=None):
        descriptor = {
            "format": 1, "app_id": "com.example.app", "channel": "stable",
            "target": self.target, "sequence": 2, "version": "1.1.0",
            "min_launcher_protocol": 1, "binary": "releases/2/app",
            "signature": "releases/2/app.sig",
        }
        descriptor_name = f"channels/com.example.app/stable/{self.target}/latest.json"
        targets = self.metadata("targets", version)
        targets["targets"] = {}
        for name, data in {
            descriptor["binary"]: payload,
            descriptor["signature"]: signature,
            descriptor_name: canonical(descriptor),
        }.items():
            target = file_info(data)
            targets["targets"][name] = target
            path = self.webroot / "targets" / name
            write(path.with_name(f'{target["hashes"]["sha256"]}.{path.name}'), data)
        encoded = self.sign(targets, targets_signers)
        write(self.webroot / "metadata" / f"{version}.targets.json", encoded)

        snapshot = self.metadata("snapshot", version)
        snapshot["meta"] = {"targets.json": {"version": version, **file_info(encoded)}}
        encoded = self.sign(snapshot)
        write(self.webroot / "metadata" / f"{version}.snapshot.json", encoded)

        expiry = datetime.now(timezone.utc) - timedelta(minutes=1) if expired else self.expires
        timestamp = self.metadata("timestamp", version, expiry)
        timestamp["meta"] = {"snapshot.json": {"version": version, **file_info(encoded)}}
        write(self.webroot / "metadata/timestamp.json", self.sign(timestamp))


def pgp_key(gnupg, identity):
    args = ("gpg", "--homedir", gnupg, "--batch", "--pinentry-mode", "loopback", "--passphrase", "")
    run(*args, "--quick-generate-key", identity, "ed25519", "sign", "1d")
    listing = run(*args, "--with-colons", "--list-keys", identity).decode("ascii").splitlines()
    fingerprints = [line.split(":")[9] for line in listing if line.startswith("fpr:")]
    if len(fingerprints) != 1 or len(fingerprints[0]) != 40:
        raise ValueError("Expected exactly one v4 OpenPGP primary signing key")
    fingerprint = fingerprints[0]
    cert = run(*args, "--export-options", "export-minimal", "--export", fingerprint)
    return cert, fingerprint


def pgp_sign(gnupg, fingerprint, payload):
    return run("gpg", "--homedir", gnupg, "--batch", "--pinentry-mode", "loopback", "--passphrase", "",
               "--local-user", fingerprint + "!", "--digest-algo", "SHA512",
               "--detach-sign", "--output", "-", input=payload)


def tls_credentials(directory):
    ca = directory / "ca.pem"
    ca_key = directory / "ca.key"
    leaf = directory / "server.pem"
    key = directory / "server.key"
    if ca.is_file():
        return ca, leaf, key
    req = directory / "server.csr"
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
        "-subj", "/CN=IROX transient test CA", "-addext", "basicConstraints=critical,CA:TRUE",
        "-addext", "keyUsage=critical,keyCertSign", "-keyout", ca_key, "-out", ca)
    run("openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
        "-keyout", key, "-out", req)
    extensions = directory / "leaf.ext"
    extensions.write_text("basicConstraints=critical,CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\n"
                          "extendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n")
    run("openssl", "x509", "-req", "-in", req, "-CA", ca, "-CAkey", ca_key, "-CAcreateserial",
        "-days", "1", "-extfile", extensions, "-out", leaf)
    return ca, leaf, key


@contextmanager
def https_repository(directory, port=0):
    webroot = directory / "web"
    webroot.mkdir(exist_ok=True)
    ca, leaf, key = tls_credentials(directory)
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(webroot))
    with http.server.ThreadingHTTPServer(("127.0.0.1", port), handler) as server:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(leaf, key)
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"https://127.0.0.1:{server.server_port}/", webroot, ca
        finally:
            server.shutdown()
            thread.join()


def app(executable, command, env, success=True):
    args = [executable] if command is None else [executable, command]
    proc = subprocess.run(args, env=env, capture_output=True, text=True, timeout=180)
    if (proc.returncode == 0) != success:
        raise RuntimeError(f"{command} unexpectedly exited {proc.returncode}\n{proc.stdout}{proc.stderr}")
    return proc


def check_launch(executable, env, expected_digest, command="launch"):
    marker = Path(env["IROX_EXAMPLE_MARKER"])
    marker.unlink(missing_ok=True)
    app(executable, command, env)
    until = time.monotonic() + 10
    while time.monotonic() < until:
        try:
            recorded = marker.read_text().strip()
        except FileNotFoundError:
            recorded = ""
        if recorded:
            break
        time.sleep(0.05)
    else:
        raise RuntimeError("Application did not report a running executable")
    launched = Path(recorded)
    if hashlib.sha256(launched.read_bytes()).digest() != expected_digest:
        raise RuntimeError(f"Launcher selected the wrong executable at {launched}")
    return launched


def exercise(directory, executable, target):
    # Linux accepts a trailer on an ELF. Give the two releases distinguishable
    # digests while running the exact same example code and handoff protocol.
    starter = executable.read_bytes()
    if not starter.startswith(b"\x7fELF"):
        raise ValueError("Expected the Linux update-desktop ELF executable")
    executable = directory / "Downloads" / "MyApp (1)"
    write(executable, starter)
    executable.chmod(0o700)
    payload = starter + b"\nIROX update-desktop test release two\n"
    untrusted_payload = starter + b"\nIROX update-desktop rejected build\n"
    broken_app = b"This test release cannot start.\n"
    gnupg = directory / "gnupg"
    gnupg.mkdir(mode=0o700)
    try:
        cert, fingerprint = pgp_key(gnupg, "Trusted fixture <trusted@example.invalid>")
        _, different_key = pgp_key(gnupg, "Different fixture <different@example.invalid>")
        good = pgp_sign(gnupg, fingerprint, payload)
        wrong = pgp_sign(gnupg, different_key, untrusted_payload)
        broken_signature = pgp_sign(gnupg, fingerprint, broken_app)
    finally:
        run("gpgconf", "--homedir", gnupg, "--kill", "all")

    cert_path = directory / "release.pgp"
    root_path = directory / "root.json"
    write(cert_path, cert)

    with https_repository(directory) as (url, webroot, ca):
        repo = Repository(webroot, root_path, target)
        env = dict(os.environ, SSL_CERT_FILE=str(ca), NO_PROXY="127.0.0.1",
                   no_proxy="127.0.0.1", IROX_EXAMPLE_REPOSITORY=url,
                   IROX_EXAMPLE_ROOT=str(root_path), IROX_EXAMPLE_PGP_CERT=str(cert_path),
                   IROX_EXAMPLE_PGP_FINGERPRINT=fingerprint,
                   IROX_EXAMPLE_MARKER=str(directory / "launched"), IROX_EXAMPLE_STATE=str(directory / "good"))
        rejected = dict(env, IROX_EXAMPLE_STATE=str(directory / "wrong-signer"))
        corrected = dict(env, IROX_EXAMPLE_STATE=str(directory / "corrected"))
        expired = dict(env, IROX_EXAMPLE_STATE=str(directory / "expired"))
        repo.publish(payload, good, version=2)
        staged = app(executable, "stage", env)
        if "Update available" not in (staged.stdout + staged.stderr):
            raise RuntimeError("The new release was staged without the availability notification")
        first_start = dict(env, IROX_EXAMPLE_STATE=str(directory / "first-start"))
        check_launch(executable, first_start, hashlib.sha256(payload).digest(), command=None)
        repo.publish(payload, good, version=1)
        app(executable, "stage", env, success=False)
        repo.publish(payload, good, version=3, expired=True)
        app(executable, "stage", expired, success=False)
        # TUF authenticates all targets and the signature mathematically verifies
        # over exactly these bytes, but the signer is outside the release keyring.
        repo.publish(untrusted_payload, wrong, version=4)
        app(executable, "stage", rejected, success=False)
        app(executable, "stage", corrected, success=False)
        # The unverified build must not reserve this release sequence/digest.
        repo.publish(payload, good, version=5)
        app(executable, "stage", corrected)
        repo.publish(payload, good, version=6, targets_signers=1)
        app(executable, "stage", dict(env, IROX_EXAMPLE_STATE=str(directory / "below-threshold")), success=False)
        repo.publish(payload, good, version=7)
        missing = webroot / "targets/releases/2" / f"{hashlib.sha256(good).hexdigest()}.app.sig"
        missing.unlink()
        fallback = hashlib.sha256(starter).digest()
        check_launch(executable, dict(env, IROX_EXAMPLE_STATE=str(directory / "missing-signature")), fallback, None)
        repo.publish(payload, b"invalid detached signature", version=8)
        check_launch(executable, dict(env, IROX_EXAMPLE_STATE=str(directory / "invalid-signature")), fallback, None)
        repo.publish(broken_app, broken_signature, version=9)
        check_launch(executable, dict(env, IROX_EXAMPLE_STATE=str(directory / "broken-program")), fallback, None)
        rotated = dict(env, IROX_EXAMPLE_STATE=str(directory / "rotated"))
        intermediate = repo.rotate_root()
        repo.publish(payload, good, version=10, expired=True)
        app(executable, "stage", rotated, success=False)
        # The new root survives even though fetching the initially expired
        # timestamp failed. Only the new timestamp key can validate revision 11.
        rotated_root = intermediate.read_bytes()
        intermediate.unlink()
        repo.publish(payload, good, version=11)
        app(executable, "stage", rotated)
        write(intermediate, rotated_root)

    # Relaunch the original file twice: pending must become the durable current
    # release on the first cold start and remain selected on the second.
    check_launch(executable, env, hashlib.sha256(payload).digest(), command=None)
    installed = check_launch(executable, env, hashlib.sha256(payload).digest())
    check_launch(executable, rejected, hashlib.sha256(starter).digest())
    check_launch(executable, corrected, hashlib.sha256(payload).digest())
    # An interrupted or externally deleted installation can recover the same
    # authenticated release. Every launch here uses the original executable.
    if not installed.is_relative_to(Path(env["IROX_EXAMPLE_STATE"])):
        raise RuntimeError("Refusing to remove a file outside the disposable test store")
    installed.unlink()
    check_launch(executable, env, hashlib.sha256(starter).digest())
    with https_repository(directory, port=urlsplit(url).port):
        app(executable, "stage", env)
    check_launch(executable, env, hashlib.sha256(payload).digest())
    if executable.read_bytes() != starter:
        raise RuntimeError("The launcher changed the original downloaded executable")
    print("Passed HTTPS staging, TUF thresholds/rotation/rollback/expiry, OpenPGP checks, offline launch and repair.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("executable", type=Path, help="path to the built update-desktop example")
    parser.add_argument("--target", default=f"{platform.machine()}-unknown-linux-gnu",
                        help="Rust target of the example binary")
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("the fixture requires Linux ELF and per-process Linux TLS trust")
    with tempfile.TemporaryDirectory(prefix="irox-update-") as scratch:
        try:
            exercise(Path(scratch), args.executable.resolve(strict=True), args.target)
        except subprocess.CalledProcessError as e:
            sys.stderr.buffer.write(e.stderr or b"")
            raise
