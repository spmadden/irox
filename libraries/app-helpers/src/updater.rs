// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Static-feed desktop updates and offline dispatch from an older downloaded executable.
//! Call [`Candidate::detect`] before ordinary startup. See the crate README and
//! the `update-desktop` example for both sides of an application handoff.

mod feed;
mod handoff;
mod instance;
mod pgp;
mod store;
#[cfg(windows)]
mod windows;

use alloc::sync::Arc;
use core::time::Duration;
pub use handoff::{Candidate, HandoffHooks};
pub use instance::{InstanceClaim, PrimaryInstance};
use irox_log::log::{debug, info, warn};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::Instant;
use store::{State, Store};

/// Cargo target of the compiled executable (including its ABI).
pub const BUILD_TARGET: &str = env!("IROX_BUILD_TARGET");

/// Dropping this handle cancels future checks. An in-flight verification
/// finishes its transaction. No timer or listener is installed globally.
pub struct UpdateWatch {
    _cancel: std::sync::mpsc::Sender<()>,
}

/// Authenticated identity of a single executable. Sequence numbers start at one.
#[derive(Debug, Clone, Eq, PartialEq, Deserialize, Serialize)]
pub struct Release {
    pub sequence: u64,
    pub version: String,
    pub sha256: [u8; 32],
}

/// Supply product identity and trust anchors from the distributed application.
/// The target is the full Rust target triple, including the ABI.
pub struct UpdateConfig {
    pub app_id: String,
    pub channel: String,
    pub target: String,
    pub running_sequence: u64,
    pub repository: String,
    pub trusted_root: Vec<u8>,
    pub openpgp_certificates: Vec<u8>,
    /// Independently authorized v4 OpenPGP primary-key fingerprints.
    pub openpgp_fingerprints: Vec<[u8; 20]>,
    /// SHA-256 hashes of authorized Windows publisher certificates in DER form.
    pub windows_publishers: Vec<[u8; 32]>,
    pub max_download_bytes: u64,
    pub handoff_timeout: Duration,
}

/// Operational measurements use a fixed set of phase and outcome labels.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Phase {
    Check,
    Download,
    VerifyOpenPgp,
    #[cfg(windows)]
    VerifyAuthenticode,
    Stage,
    Launch,
}

#[derive(Debug, Clone)]
pub enum UpdateEvent {
    Available(Release),
    ReadyOnRestart(Release),
    Activated(Release),
    Recovered(Release),
    /// Includes failed operations. Byte counts refer to completed transfers.
    Finished {
        phase: Phase,
        elapsed: Duration,
        error: Option<ErrorKind>,
        bytes: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    Current,
    PreviouslyFailed(Release),
    ReadyOnRestart(Release),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// Continue starting or serving this process.
    RunHere,
    /// The child owns the session. The caller may now exit normally.
    HandedOff,
}

#[derive(Clone)]
pub struct Updater {
    config: Arc<UpdateConfig>,
    root: PathBuf,
    observer: Arc<dyn Fn(UpdateEvent) + Send + Sync>,
}

impl Updater {
    /// Select the OS's per-user local data directory. No write to the download
    /// directory and no administrator privileges are required.
    pub fn new(config: UpdateConfig) -> io::Result<Self> {
        let base = crate::ShellFolder::AppDataLocal.get_path().ok_or_else(|| {
            io::Error::new(ErrorKind::NotFound, "missing per-user data directory")
        })?;
        Self::in_directory(config, &base)
    }

    /// Use a trusted private base (useful for portable installations and tests).
    /// Each product, channel and target has its own store even under the same base.
    pub fn in_directory(config: UpdateConfig, base: &Path) -> io::Result<Self> {
        if !base.is_absolute()
            || ![&config.app_id, &config.channel, &config.target]
                .into_iter()
                .all(|id| valid_component(id))
            || config.target != BUILD_TARGET
            || config.running_sequence == 0
            || config.max_download_bytes == 0
            || !(Duration::from_millis(1)..=Duration::from_secs(600))
                .contains(&config.handoff_timeout)
            || config.trusted_root.is_empty()
            || config.openpgp_certificates.is_empty()
            || config.openpgp_fingerprints.is_empty()
            || cfg!(windows) && config.windows_publishers.is_empty()
        {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "invalid desktop updater configuration",
            ));
        }
        feed::base_directory(&config.repository)?;
        let root = base
            .join(&config.app_id)
            .join("updates")
            .join(&config.channel)
            .join(&config.target);
        Ok(Self {
            config: Arc::new(config),
            root,
            observer: Arc::new(|_| {}),
        })
    }

    /// Acquire exclusive UI ownership, or notify the current owner's event loop.
    pub fn claim_instance(&self) -> io::Result<InstanceClaim> {
        // Hold the transaction gate across the instance claim. A third launch
        // cannot take ownership between the old and new primary during handoff.
        let _transaction = Store::wait_open(&self.root)?;
        instance::claim_instance(&self.root)
    }

    /// Claim exclusive UI/data ownership inside `Candidate::ready` or the
    /// old application's `HandoffHooks::resume`. Both are called while the
    /// coordinator owns the transaction lock. Contention returns `WouldBlock`.
    pub fn acquire_handoff_instance(&self) -> io::Result<PrimaryInstance> {
        instance::acquire_primary(&self.root)
    }

    /// Events run on the calling thread. GUI applications can forward them to
    /// their event loop. Logs use the host's existing `log` subscriber.
    #[must_use]
    pub fn with_observer<F: Fn(UpdateEvent) + Send + Sync + 'static>(
        mut self,
        observer: F,
    ) -> Self {
        self.observer = Arc::new(observer);
        self
    }

    /// Start a check on a dedicated thread. Dropping the handle detaches the
    /// worker. Offline startup never needs to wait for this operation.
    pub fn check_in_background(&self) -> io::Result<JoinHandle<io::Result<CheckOutcome>>> {
        let updater = self.clone();
        thread::Builder::new()
            .name("desktop-update".into())
            .spawn(move || updater.check_and_stage())
    }

    /// Check at startup and then at the specified interval after each completed
    /// check. Keep the returned handle alive for the application's lifetime.
    pub fn watch_in_background(&self, interval: Duration) -> io::Result<UpdateWatch> {
        if interval.is_zero() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "update interval must be positive",
            ));
        }
        let (cancel, receiver) = std::sync::mpsc::channel();
        let updater = self.clone();
        thread::Builder::new()
            .name("desktop-update-watch".into())
            .spawn(move || loop {
                let _ = updater.check_and_stage();
                if receiver.recv_timeout(interval)
                    != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                {
                    break;
                }
            })?;
        Ok(UpdateWatch { _cancel: cancel })
    }

    /// Fetch fresh TUF metadata and stage a fully verified candidate. May do
    /// blocking disk/crypto work. Run on a worker, away from the GUI thread.
    pub fn check_and_stage(&self) -> io::Result<CheckOutcome> {
        let started = Instant::now();
        let result = self.fetch_release();
        self.measure(Phase::Check, started, &result, None);
        result
    }

    fn fetch_release(&self) -> io::Result<CheckOutcome> {
        // Validate the local release floor before touching the network or TUF
        // checkpoint. A damaged state file must never reset update trust.
        Store::open(&self.root)?.read()?;
        let config = &self.config;
        let feed = feed::Feed::open(
            &config.repository,
            &config.trusted_root,
            &self.root.join("tuf"),
        )?;
        let descriptor = feed.latest(
            &config.app_id,
            &config.channel,
            &config.target,
            config.max_download_bytes,
        )?;
        let release = Release {
            sequence: descriptor.sequence,
            version: descriptor.version.clone(),
            sha256: descriptor.sha256,
        };
        {
            let store = Store::open(&self.root)?;
            let state = store.read()?;
            check_sequence(&state, &release)?;
            if release.sequence <= config.running_sequence {
                return Ok(CheckOutcome::Current);
            }
            if state
                .failed
                .as_ref()
                .is_some_and(|failed| failed.sha256 == release.sha256)
            {
                return Ok(CheckOutcome::PreviouslyFailed(release));
            }
            let current = state.current.as_ref() == Some(&release);
            let pending = state.pending.as_ref() == Some(&release);
            if (current || pending) && store.cached_matches(&release)? {
                if pending {
                    drop(store);
                    drop(feed);
                    (self.observer)(UpdateEvent::ReadyOnRestart(release.clone()));
                    return Ok(CheckOutcome::ReadyOnRestart(release));
                }
                return Ok(CheckOutcome::Current);
            }
        }
        info!(target: "irox::updater", "release available sequence={}", release.sequence);
        (self.observer)(UpdateEvent::Available(release.clone()));
        let (mut file, temporary) =
            store::private_tempfile(&self.root, std::env::consts::EXE_SUFFIX)?;
        let started = Instant::now();
        let signature = feed.download(&descriptor, &mut file);
        drop(file); // Native publisher verification reopens the file.
        self.measure(
            Phase::Download,
            started,
            &signature,
            Some(descriptor.length),
        );
        let signature = signature?;
        let path = temporary.get_path();
        self.sync_phase(Phase::VerifyOpenPgp, || {
            pgp::verify(
                &config.openpgp_certificates,
                &config.openpgp_fingerprints,
                &signature,
                path,
            )
        })?;
        #[cfg(windows)]
        self.sync_phase(Phase::VerifyAuthenticode, || {
            windows::verify(path, &config.windows_publishers)
        })?;
        let outcome = self.sync_phase(Phase::Stage, || {
            let store = Store::open(&self.root)?;
            let mut state = store.read()?;
            check_sequence(&state, &release)?;
            if state
                .failed
                .as_ref()
                .is_some_and(|failed| failed.sha256 == release.sha256)
            {
                return Ok(CheckOutcome::PreviouslyFailed(release.clone()));
            }
            store.stage(path, &release)?;
            state.highest = release.sequence;
            state.highest_digest = Some(release.sha256);
            let outcome = if state.current.as_ref() == Some(&release) {
                CheckOutcome::Current
            } else {
                state.pending = Some(release.clone());
                CheckOutcome::ReadyOnRestart(release.clone())
            };
            store.write(&state)?;
            store.prune(&state);
            Ok(outcome)
        })?;
        drop(feed);
        if let CheckOutcome::ReadyOnRestart(release) = &outcome {
            (self.observer)(UpdateEvent::ReadyOnRestart(release.clone()));
        }
        Ok(outcome)
    }

    /// Offline entry point used both on double-click and by "Restart now".
    /// Call only outside candidate mode. Pass the user's application arguments
    /// (excluding argv[0]). A rejected pending release falls back to current.
    pub fn launch_cached<H: HandoffHooks + ?Sized>(
        &self,
        args: &[OsString],
        hooks: &mut H,
    ) -> io::Result<LaunchOutcome> {
        self.sync_phase(Phase::Launch, || {
            let mut events = Vec::new();
            let result = self.launch_from_store(args, hooks, &mut events);
            // A callback can query the store or request another launch.
            for event in events {
                (self.observer)(event);
            }
            result
        })
    }

    fn launch_from_store<H: HandoffHooks + ?Sized>(
        &self,
        args: &[OsString],
        hooks: &mut H,
        events: &mut Vec<UpdateEvent>,
    ) -> io::Result<LaunchOutcome> {
        let store = Store::wait_open(&self.root)?;
        let mut state = match store.read() {
            Ok(state) => state,
            Err(error) if error.kind() == ErrorKind::InvalidData => {
                // Only the executable already launched outside the cache may
                // continue on its own authority. Do not consult or repair slots.
                let versions = std::fs::canonicalize(self.root.join("versions"))?;
                if std::fs::canonicalize(std::env::current_exe()?)?.starts_with(versions) {
                    return Err(error);
                }
                warn!(target: "irox::updater", "invalid local release state; running original executable: {error}");
                return Ok(LaunchOutcome::RunHere);
            }
            Err(error) => return Err(error),
        };
        if let Some(interrupted) = state.trial.take() {
            if store.cached_matches(&interrupted)? {
                state.reject(&interrupted);
            } else {
                state.remove_from_launch_slots(&interrupted);
            }
            store.write(&state)?;
            events.push(UpdateEvent::Recovered(interrupted));
        }
        // There are at most three distinct local candidates: pending, current,
        // and previous. Never fetch a fallback and never lower the high-water mark.
        for _ in 0..3 {
            let Some(release) = state.pending.as_ref().or(state.current.as_ref()).cloned() else {
                break;
            };
            if release.sequence <= self.config.running_sequence {
                break;
            }
            let path = store.executable(&release);
            if !store.cached_matches(&release)? {
                state.remove_from_launch_slots(&release);
                store.write(&state)?;
                events.push(UpdateEvent::Recovered(release));
                continue;
            }
            let before = state.clone();
            state.trial = Some(release.clone());
            if let Err(error) = store.write(&state) {
                // A failed directory flush may have published the trial marker.
                // No child has executed. Undo it while we still hold the lock.
                if store.read()?.trial.is_some() {
                    store.write(&before)?;
                }
                return Err(error);
            }
            let outcome = handoff::launch(&path, args, self.config.handoff_timeout, hooks, || {
                state.trial = None;
                state.pending = None;
                if state.current.as_ref() != Some(&release) {
                    state.previous = state.current.replace(release.clone());
                }
                store.write(&state)
            });
            match outcome {
                Ok(()) => {
                    info!(target: "irox::updater", "handoff committed sequence={}", release.sequence);
                    store.prune(&state);
                    events.push(UpdateEvent::Activated(release));
                    return Ok(LaunchOutcome::HandedOff);
                }
                Err(handoff::HandoffError::Uncertain(error)) => return Err(error),
                Err(handoff::HandoffError::Deferred(error)) => {
                    // Quiesce, coordinator setup and persistence failures say
                    // nothing about the candidate. Preserve its pending slot.
                    store.write(&before)?;
                    return if error.kind() == ErrorKind::WouldBlock {
                        Ok(LaunchOutcome::RunHere)
                    } else {
                        Err(error)
                    };
                }
                Err(handoff::HandoffError::Stopped(error)) => {
                    state = before;
                    warn!(target: "irox::updater", "handoff failed sequence={} error={}", release.sequence, error);
                    state.reject(&release);
                    store.write(&state)?;
                    events.push(UpdateEvent::Recovered(release));
                }
            }
        }
        Ok(LaunchOutcome::RunHere)
    }

    fn sync_phase<T, F: FnOnce() -> io::Result<T>>(
        &self,
        phase: Phase,
        operation: F,
    ) -> io::Result<T> {
        #[cfg(feature = "profiling")]
        profiling::scope!("desktop updater", phase.label());
        let started = Instant::now();
        let result = operation();
        self.measure(phase, started, &result, None);
        result
    }

    fn measure<T>(
        &self,
        phase: Phase,
        started: Instant,
        result: &io::Result<T>,
        bytes: Option<u64>,
    ) {
        let elapsed = started.elapsed();
        let error = result.as_ref().err().map(io::Error::kind);
        let bytes = bytes.filter(|_| error.is_none());
        if let Err(cause) = result {
            warn!(target: "irox::updater", "phase={} elapsed_ms={} error={cause}", phase.label(), elapsed.as_millis());
        } else {
            debug!(target: "irox::updater", "phase={} elapsed_ms={} bytes={bytes:?}", phase.label(), elapsed.as_millis());
        }
        (self.observer)(UpdateEvent::Finished {
            phase,
            elapsed,
            error,
            bytes,
        });
    }
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Download => "download",
            Self::VerifyOpenPgp => "verify_openpgp",
            #[cfg(windows)]
            Self::VerifyAuthenticode => "verify_authenticode",
            Self::Stage => "stage",
            Self::Launch => "launch",
        }
    }
}

impl State {
    fn reject(&mut self, release: &Release) {
        if self
            .failed
            .as_ref()
            .is_none_or(|failed| release.sequence >= failed.sequence)
        {
            self.failed = Some(release.clone());
        }
        self.remove_from_launch_slots(release);
    }

    fn remove_from_launch_slots(&mut self, release: &Release) {
        if self.previous.as_ref() == Some(release) {
            self.previous = None;
        }
        if self.pending.as_ref() == Some(release) {
            self.pending = None;
        }
        if self.current.as_ref() == Some(release) {
            self.current = self.previous.take().filter(|previous| previous != release);
        }
    }
}

fn check_sequence(state: &State, release: &Release) -> io::Result<()> {
    use core::cmp::Ordering;
    match release.sequence.cmp(&state.highest) {
        Ordering::Less => Err(io::Error::new(
            ErrorKind::InvalidData,
            "release sequence rollback",
        )),
        Ordering::Equal if state.highest_digest != Some(release.sha256) => Err(io::Error::new(
            ErrorKind::InvalidData,
            "sequence reused for different executable",
        )),
        _ => Ok(()),
    }
}

fn valid_component(id: &str) -> bool {
    let stem = id.split('.').next().unwrap_or_default();
    let reserved = irox_tools::fs::WINDOWS_PROHIBITED_FILE_NAMES
        .iter()
        .any(|name| stem.eq_ignore_ascii_case(name));
    !reserved
        && !id.is_empty()
        && id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && !id.ends_with('.')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn)] // Assertions report contract failures; ? preserves I/O diagnostics.
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn updater(base: &Path) -> io::Result<Updater> {
        Updater::in_directory(
            UpdateConfig {
                app_id: "org.example.updater-test".into(),
                channel: "stable".into(),
                target: BUILD_TARGET.into(),
                running_sequence: 1,
                repository: "https://updates.example.test/".into(),
                trusted_root: vec![1],
                openpgp_certificates: vec![2],
                openpgp_fingerprints: vec![[3; 20]],
                windows_publishers: vec![[4; 32]],
                max_download_bytes: 1024,
                handoff_timeout: Duration::from_secs(1),
            },
            base,
        )
    }

    #[test]
    fn cold_launch_waits_through_foreground_handoff() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let updater = updater(temp.get_path())?;
        let InstanceClaim::Primary(old) = updater.claim_instance()? else {
            return Err(io::Error::other("cold start failed to claim instance"));
        };

        let transaction = Store::wait_open(&updater.root)?;
        drop(old); // Quiesce releases the application's data and focus lock.
        let other = updater.clone();
        let (claimed, observed) = mpsc::channel();
        let launcher = thread::spawn(move || {
            claimed
                .send(
                    other
                        .claim_instance()
                        .map(|claim| matches!(claim, InstanceClaim::Secondary)),
                )
                .unwrap();
        });
        assert!(
            matches!(
                observed.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "an ordinary launcher bypassed the in-progress transaction"
        );
        let new = updater.acquire_handoff_instance()?;
        drop(transaction);
        assert!(
            observed
                .recv_timeout(Duration::from_secs(5))
                .map_err(io::Error::other)??,
            "the new primary should have received focus"
        );
        launcher
            .join()
            .map_err(|_| io::Error::other("launch thread panicked"))?;
        assert!(
            new.take_focus_request()?,
            "the secondary did not request focus"
        );
        Ok(())
    }

    #[test]
    fn damaged_state_allows_seed_start_and_prevents_update_checks() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let updater = updater(temp.get_path())?;
        drop(Store::open(&updater.root)?);
        let state = updater.root.join("state.json");
        let corrupt = b"{invalid";
        std::fs::write(&state, corrupt)?;
        assert_eq!(updater.launch_cached(&[], &mut ())?, LaunchOutcome::RunHere);
        assert!(
            matches!(updater.check_and_stage(), Err(error) if error.kind() == ErrorKind::InvalidData),
            "updates cannot proceed after loss of the release floor"
        );
        assert!(
            !updater.root.join("tuf").exists(),
            "a failed local read must not advance TUF metadata"
        );
        assert_eq!(std::fs::read(state)?, corrupt);
        Ok(())
    }

    #[test]
    fn corrupt_cache_can_be_repaired_and_older_failures_do_not_unblock_newer_ones() -> io::Result<()>
    {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let updater = updater(temp.get_path())?;
        let release = Release {
            sequence: 3,
            version: "3".into(),
            sha256: irox_tools::hash::SHA256::new().hash(b"correct update"),
        };
        let source = temp.get_path().join("release");
        std::fs::write(&source, b"correct update")?;
        {
            let store = Store::open(&updater.root)?;
            store.write(&State {
                pending: Some(release.clone()),
                highest: release.sequence,
                highest_digest: Some(release.sha256),
                ..State::default()
            })?;
            std::fs::write(store.executable(&release), b"corrupt")?;
        }
        assert_eq!(updater.launch_cached(&[], &mut ())?, LaunchOutcome::RunHere);
        let store = Store::open(&updater.root)?;
        let mut state = store.read()?;
        assert!(
            state.pending.is_none() && state.failed.is_none(),
            "corruption must allow the same signed release to be staged again"
        );
        check_sequence(&state, &release)?;
        store.stage(&source, &release)?;
        assert!(
            store.cached_matches(&release)?,
            "repair must publish the verified artifact"
        );
        state.reject(&release);
        state.reject(&Release {
            sequence: 2,
            version: "2".into(),
            sha256: [4; 32],
        });
        assert_eq!(state.failed, Some(release));
        Ok(())
    }

    #[test]
    fn recovery_callback_observes_unlocked_committed_state() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let updater = updater(temp.get_path())?;
        let trial = Release {
            sequence: 2,
            version: "2".into(),
            sha256: irox_tools::hash::SHA256::new().hash(b"candidate"),
        };
        let state = State {
            pending: Some(trial.clone()),
            trial: Some(trial.clone()),
            highest: 2,
            highest_digest: Some(trial.sha256),
            ..State::default()
        };
        {
            let store = Store::open(&updater.root)?;
            std::fs::write(store.executable(&trial), b"candidate")?;
            store.write(&state)?;
        }
        let root = updater.root.clone();
        let (sent, received) = mpsc::channel();
        let updater = updater.with_observer(move |event| {
            if let UpdateEvent::Recovered(_) = event {
                sent.send(Store::open(&root).and_then(|store| store.read()))
                    .unwrap();
            }
        });
        assert_eq!(updater.launch_cached(&[], &mut ())?, LaunchOutcome::RunHere);
        let committed = received.try_recv().map_err(io::Error::other)??;
        assert_eq!(committed.failed, Some(trial));
        assert!(
            committed.trial.is_none() && committed.pending.is_none(),
            "interrupted trial must be cleared"
        );
        Ok(())
    }
}
