# IROX application helpers

`irox-app-helpers` provides desktop application, CLI, and process helpers. Enable the
`desktop-updater` Cargo feature for the native, single-executable updater. The executable
the user originally downloaded acts as the launcher. Verified releases are stored alongside
one another under the user's local application data directory. Opening the original file
again works offline and starts the most recently accepted healthy release.

## Embed the updater

1. Embed an `UpdateConfig` in every build. Use a stable app ID, channel, full target triple,
   HTTPS repository base, release sequence, TUF root metadata, OpenPGP release certificates
   and their full primary-key fingerprints, and Windows publisher pins. Set the download
   size and handoff deadline for your app.
   Use `updater::BUILD_TARGET` for the compiled binary's target triple.
   `Updater::new` chooses the per-user location. Pass a private absolute base to
   `Updater::in_directory` for a portable installation. Its Windows ACL must restrict
   writes to the owner and trusted OS accounts. The launcher trusts its local state.
2. Call `Candidate::detect()?` at process entry. A candidate initializes in standby, then
   calls `candidate.ready(|| acquire_resources())?`. Acquire the instance lock and
   application data in that callback. Enter the event loop after it returns successfully.
   Exit on a handoff error. Keep persistent data compatible with fallback during the trial.
3. For an ordinary start, pass the original arguments (excluding `argv[0]`) to
   `updater.launch_cached(&args, &mut hooks)`. `RunHere` starts the local app.
   `HandedOff` means the successor owns the session and the old process may exit.
   On a live restart, `HandoffHooks::quiesce` saves user work and releases exclusive
   resources only after the child initializes. Return `WouldBlock` to defer the restart.
   `resume` reacquires resources if the trial fails. Use `()` for a cold start with no
   resources to release. The launcher retains the previous healthy binary for recovery.
4. Connect `with_observer` to the UI event loop. `UpdateEvent::Available` announces a
   newer authenticated descriptor while the download is pending. Enable **Restart now**
   when `ReadyOnRestart` arrives. That button calls `launch_cached` with the live hooks.
   **Later** leaves the update pending for the next launch. Keep the handle returned by
   `watch_in_background(interval)` alive to check immediately and periodically. Dropping
   it cancels future checks. Use `check_in_background` for a one-off check, or call the
   synchronous `check_and_stage` on an application worker. All three use the same
   verification and staging path.

For a single-window app, call `updater.claim_instance()` on ordinary entry before
launching from the cache. Exit on `InstanceClaim::Secondary`. Hold the primary guard
while the app owns the session and poll `take_focus_request()` to raise its window.
Release that guard in `quiesce`, reclaim it with `acquire_handoff_instance()` in
`resume`, and use the same method in the candidate's `ready` callback. The
application owns window focus and decides how to restore its UI and saved work.

## Publish to a static HTTPS host

The repository base contains `metadata/` and `targets/`. The client supports TUF v1
canonical JSON and the four top-level roles `root`, `timestamp`, `snapshot` and
`targets`. Configure Ed25519 keys, thresholds, UTC expiration dates, and SHA-256 key IDs.
Use unique JSON object names, integer numbers and strings without control characters.
Each threshold counts distinct authorized signing keys. Every link to snapshot or
targets metadata needs a version, exact byte length and SHA-256. Use top-level
targets for the executable, its detached signature, and the release descriptor.
Include the exact length and SHA-256 of each object. Place the descriptor at
`channels/<app_id>/<channel>/<target>/latest.json`. A Windows descriptor looks like this.

```json
{
  "format": 1,
  "app_id": "com.example.app",
  "channel": "stable",
  "target": "x86_64-pc-windows-msvc",
  "sequence": 42,
  "version": "1.4.0",
  "min_launcher_protocol": 1,
  "binary": "releases/42/x86_64-pc-windows-msvc/app.exe",
  "signature": "releases/42/x86_64-pc-windows-msvc/app.exe.sig"
}
```

Use a new, strictly increasing positive sequence for each release in that stream.
`version` is its display label. Keep release paths immutable. On Windows, Authenticode-sign
the final executable and apply any publisher timestamp before creating the detached
OpenPGP signature over the entire file. On other platforms, sign the final executable
directly. GnuPG is a publisher tool. The application verifies signatures in-process.

Provision a dedicated GnuPG v4 Ed25519 primary signing key with one user ID and one
positive signing-authorized self-certification. Export its minimal binary certificate
and configure its full 20-byte primary fingerprint in `openpgp_fingerprints` using a
trusted copy. The v1 verifier accepts this primary-key profile with a single binary
detached signature and SHA-256, SHA-384, or SHA-512. It rejects armor, signing subkeys,
revocation packets and additional identities. It checks the self-signature, the signed
issuer fingerprint, and key and signature validity times. For a new release identity,
`gpg --quick-generate-key 'Example Release <release@example.invalid>' ed25519 sign 2y`
creates a primary signing key. Set `RELEASE_KEY` to the full 40-hex-digit fingerprint
of your dedicated key, then produce the release certificate and artifact signature.

```sh
gpg --export-options export-minimal --export "$RELEASE_KEY" > release-key.pgp
gpg --local-user "${RELEASE_KEY}!" --digest-algo SHA512 --detach-sign --output app.exe.sig app.exe
```

Upload release objects and their descriptor, then publish the referencing signed
targets and snapshot metadata, and publish timestamp metadata last. Follow the
repository's TUF consistent-snapshot naming policy. Maintain expiring metadata even
between releases and keep the root signing keys offline. Publish each numbered root
transition with the thresholds required by both the previous and new root. Distribute
the first trusted root, release certificates and pins with the original executable.
Delegations and alternative TUF signing algorithms are outside the v1 profile.

On Windows, configure `windows_publishers` with SHA-256 fingerprints of the
DER-encoded publisher leaf certificates. The in-process `irox-winpe` verifier checks
the embedded PE image digest, CMS signed attributes, signature, and matching leaf pin.
It hashes each signer's attributes in their original on-disk order, including when
the CMS decoder presents those attributes in a different order.
The supported PE32/PE32+ profile uses a single certificate table entry at EOF,
contiguous raw sections, SHA-256, and either RSA PKCS#1 v1.5 or ECDSA P-384.
Catalog-only signatures are unsupported. The pin authorizes that certificate directly
until removed. This policy omits Windows trust-store chain building, certificate
expiry and key-usage checks, timestamp authority validation and online revocation.
Previously accepted binaries launch offline after the launcher rechecks their
recorded whole-file SHA-256.

TUF root rotations follow TUF's signed transition protocol. Rotate embedded OpenPGP
certificates, fingerprints and publisher pins by staging a bridge release signed with
the existing credentials and shipping overlapping old and new trust anchors in that
release. Concatenate the minimal binary OpenPGP certificates in its embedded keyring.
Keep a route to that bridge for clients which miss the overlap. An old installation
that sees only a release signed exclusively by new credentials needs a trusted
replacement download.

Format 1 installs one executable. An archive format could specify a signed file
manifest and entry point, bound expanded size and file count, and extract into a
private version directory. Verify the extracted files and each Windows executable
before handing that directory to the existing activation and recovery process.

## Diagnostics and verification

Install the host application's `log` logger to receive `irox::updater` events.
`UpdateEvent::Finished` supplies the phase, elapsed duration, error kind and completed
transfer byte count where applicable. The `profiling` Cargo feature enables the
workspace's Puffin-backed profiling scopes for updater phases and process handoff.
Use `puffin::set_scopes_on(true)` in a profiling-enabled host and call
`puffin::GlobalProfiler::lock().new_frame()` from its normal frame loop.
Inspect the capture with the host's Puffin viewer. UI callbacks should queue
work onto the UI thread.

The runnable example accepts `stage` to check and download, `launch` to dispatch
offline, and no arguments for normal startup. Its trust and storage environment
variables are fixture inputs. Embed those settings in a shipped application.
[update-desktop example](examples/update-desktop.rs)

From the checkout root, use the following commands for the Rust tests and Linux
end-to-end fixture. The fixture uses Python 3.10+ with its standard library, GnuPG
and OpenSSL 3. It opens a temporary `Downloads/MyApp (1)`, generates disposable
trust anchors and hosts a static HTTPS repository on loopback. It stops the server
for offline restarts, tests recovery after deleting the cached binary, and compares
the original downloaded file with its starting bytes.

```sh
cargo test -p irox-app-helpers --features desktop-updater
cargo test -p irox-openpgp --test release
cargo test -p irox-winpe --features authenticode
cargo build -p irox-app-helpers --features desktop-updater --example update-desktop
python3 libraries/app-helpers/tests/update_fixtures/exercise.py target/debug/examples/update-desktop
```
