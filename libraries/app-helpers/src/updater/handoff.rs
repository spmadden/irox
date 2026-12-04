// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Readiness and ownership transfer between two versions of an application.

use core::net::{Ipv4Addr, SocketAddrV4};
use core::time::Duration;
use irox_log::log::debug;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Instant;

const TICKET_ENV: &str = "IROX_APP_HANDOFF_V1";
const MAGIC: &[u8; 4] = b"IXH1";
const PREPARED: u8 = 1;
const ACQUIRE: u8 = 2;
const HEALTHY: u8 = 3;
const COMMITTED: u8 = 4;
const BUSY: u8 = 5;
const POLL: Duration = Duration::from_millis(10);

#[cfg(unix)]
fn secret() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(windows)]
fn secret() -> io::Result<[u8; 32]> {
    use windows::Security::Cryptography::CryptographicBuffer;
    let mut bytes = [0; 32];
    for word in bytes.chunks_exact_mut(4) {
        let random = CryptographicBuffer::GenerateRandomNumber().map_err(io::Error::other)?;
        word.copy_from_slice(&random.to_ne_bytes());
    }
    Ok(bytes)
}

#[cfg(not(any(unix, windows)))]
fn secret() -> io::Result<[u8; 32]> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "no desktop entropy source",
    ))
}

/// An exclusively created file in the store's private version directory. The
/// filename is independent of the authentication keys carried inside.
struct Ticket {
    path: PathBuf,
    cleanup: bool,
}

impl Ticket {
    fn create(directory: &Path) -> io::Result<(Self, File)> {
        let name = irox_tools::hex::to_hex_str_lower(&secret()?);
        let path = directory.join(format!(".handoff-{name}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path)?;
        Ok((
            Self {
                path,
                cleanup: true,
            },
            file,
        ))
    }

    fn remove(&mut self) -> io::Result<()> {
        fs::remove_file(&self.path)?;
        self.cleanup = false;
        Ok(())
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Application callbacks on the running instance. Both must return promptly.
///
/// Quiesce saves work and releases exclusive resources while the app stays alive.
/// Return `WouldBlock` to defer a restart. Resume must tolerate a partially
/// completed quiesce. It runs after the candidate has stopped.
pub trait HandoffHooks {
    fn quiesce(&mut self) -> io::Result<()>;
    fn resume(&mut self) -> io::Result<()>;
}

/// For cold launches and applications with no exclusively owned resources.
impl HandoffHooks for () {
    fn quiesce(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn resume(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn timeout() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "application handoff timed out")
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid application handoff")
}

fn deadline(limit: Duration) -> io::Result<Instant> {
    Instant::now().checked_add(limit).ok_or_else(invalid)
}

fn remaining(end: Instant) -> io::Result<Duration> {
    let left = end.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(timeout());
    }
    Ok(left)
}

// Recompute the deadline on partial reads so a peer cannot extend the timeout
// by sending one byte at a time.
fn receive(stream: &mut TcpStream, mut data: &mut [u8], end: Instant) -> io::Result<()> {
    while !data.is_empty() {
        stream.set_read_timeout(Some(remaining(end)?))?;
        match stream.read(data) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "handoff peer exited",
                ))
            }
            Ok(n) => data = data.split_at_mut(n).1,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(timeout()),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn expect(stream: &mut TcpStream, expected: u8, end: Instant) -> io::Result<()> {
    let mut byte = [0];
    receive(stream, &mut byte, end)?;
    if byte == [expected] {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn send(stream: &mut TcpStream, bytes: &[u8], end: Instant) -> io::Result<()> {
    stream.set_write_timeout(Some(remaining(end)?))?;
    stream.write_all(bytes).map_err(|e| {
        if e.kind() == io::ErrorKind::WouldBlock {
            timeout()
        } else {
            e
        }
    })
}

/// A child process launched for an activation trial or ordinary cached launch.
/// The application must exit on any error from `detect` or `ready`.
pub struct Candidate {
    stream: TcpStream,
    end: Instant,
}

impl Candidate {
    /// Call once at process entry, before checking the store or creating any
    /// children. The parent consumes the private ticket during authentication.
    /// Subsequently inherited environment and all original argv/stdio stay usable.
    pub fn detect() -> io::Result<Option<Self>> {
        let Some(path) = std::env::var_os(TICKET_ENV) else {
            return Ok(None);
        };
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if !metadata.is_file() || metadata.len() != 4 + 2 + 8 + 32 + 32 {
            return Err(invalid());
        }
        let mut file = File::open(path)?;
        let mut magic = [0; 4];
        let mut port = [0; 2];
        let mut millis = [0; 8];
        let mut client_key = [0; 32];
        let mut server_key = [0; 32];
        file.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(invalid());
        }
        file.read_exact(&mut port)?;
        file.read_exact(&mut millis)?;
        file.read_exact(&mut client_key)?;
        file.read_exact(&mut server_key)?;
        drop(file);

        let end = deadline(Duration::from_millis(u64::from_be_bytes(millis)))?;
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, u16::from_be_bytes(port));
        let mut stream = TcpStream::connect_timeout(&addr.into(), remaining(end)?)?;
        send(&mut stream, &client_key, end)?;
        send(&mut stream, &std::process::id().to_be_bytes(), end)?;
        let mut proof = [0; 32];
        receive(&mut stream, &mut proof, end)?;
        if proof != server_key {
            return Err(invalid());
        }
        Ok(Some(Self { stream, end }))
    }

    /// After standby initialization, acquire exclusive resources when asked.
    /// Enter the ordinary app/event loop only after this method succeeds. If
    /// the coordinator dies before commit permission arrives, the socket closes
    /// and this method fails. The app must exit to release acquired resources.
    pub fn ready<F>(mut self, acquire: F) -> io::Result<()>
    where
        F: FnOnce() -> io::Result<()>,
    {
        send(&mut self.stream, &[PREPARED], self.end)?;
        expect(&mut self.stream, ACQUIRE, self.end)?;
        if let Err(error) = acquire() {
            if error.kind() == io::ErrorKind::WouldBlock {
                send(&mut self.stream, &[BUSY], self.end)?;
            }
            return Err(error);
        }
        send(&mut self.stream, &[HEALTHY], self.end)?;
        expect(&mut self.stream, COMMITTED, self.end)
    }
}

#[derive(Debug)]
pub(super) enum HandoffError {
    /// The candidate could not initialize. The old instance owns the session.
    Stopped(io::Error),
    /// Local setup, quiescence, resource contention or commit failed. The
    /// candidate is stopped, the old instance owns the session and the cached
    /// release should remain eligible for another attempt.
    Deferred(io::Error),
    /// The candidate could not be reaped, or the previous instance could not resume.
    Uncertain(io::Error),
}

impl From<io::Error> for HandoffError {
    fn from(value: io::Error) -> Self {
        Self::Deferred(value)
    }
}

fn accept_child(
    listener: &TcpListener,
    child: &mut Child,
    key: &[u8; 32],
    end: Instant,
) -> Result<TcpStream, HandoffError> {
    loop {
        let left = remaining(end).map_err(HandoffError::Stopped)?;
        if child.try_wait()?.is_some() {
            return Err(HandoffError::Stopped(io::Error::other(
                "candidate exited before connecting",
            )));
        }
        match listener.accept() {
            Ok((mut socket, _)) => {
                // An unrelated loopback client is given only a brief opportunity
                // to authenticate before we accept the next connection.
                let auth_end = deadline(left.min(Duration::from_secs(1)))?;
                let mut proof = [0; 32];
                let mut pid = [0; 4];
                if receive(&mut socket, &mut proof, auth_end).is_ok()
                    && proof == *key
                    && receive(&mut socket, &mut pid, auth_end).is_ok()
                    && u32::from_be_bytes(pid) == child.id()
                {
                    return Ok(socket);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(left.min(POLL));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

fn spawn_error(error: io::Error) -> HandoffError {
    match error.kind() {
        io::ErrorKind::WouldBlock
        | io::ErrorKind::OutOfMemory
        | io::ErrorKind::Interrupted
        | io::ErrorKind::PermissionDenied
        | io::ErrorKind::ResourceBusy
        | io::ErrorKind::ExecutableFileBusy
        | io::ErrorKind::StorageFull => HandoffError::Deferred(error),
        _ => HandoffError::Stopped(error),
    }
}

fn stop(child: &mut Child) -> io::Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    if let Err(e) = child.kill() {
        if child.try_wait()?.is_none() {
            return Err(e);
        }
        return Ok(());
    }
    let end = deadline(Duration::from_secs(2))?;
    while child.try_wait()?.is_none() {
        std::thread::sleep(remaining(end)?.min(POLL));
    }
    Ok(())
}

pub(super) fn launch<H, F>(
    executable: &Path,
    args: &[OsString],
    limit: Duration,
    hooks: &mut H,
    commit: F,
) -> Result<(), HandoffError>
where
    H: HandoffHooks + ?Sized,
    F: FnOnce() -> io::Result<()>,
{
    #[cfg(feature = "profiling")]
    profiling::scope!("launcher handoff");
    if !executable.is_absolute() || limit < Duration::from_millis(1) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid handoff path or deadline",
        )
        .into());
    }
    let end = deadline(limit)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let client_key = secret()?;
    let server_key = secret()?;
    let dir = executable.parent().ok_or_else(invalid)?;
    let (mut ticket, mut file) = Ticket::create(dir)?;
    file.write_all(MAGIC)?;
    file.write_all(&listener.local_addr()?.port().to_be_bytes())?;
    let millis = u64::try_from(limit.as_millis()).map_err(|_| invalid())?;
    file.write_all(&millis.to_be_bytes())?;
    file.write_all(&client_key)?;
    file.write_all(&server_key)?;
    file.flush()?;
    drop(file);
    let mut child = Command::new(executable)
        .args(args)
        .env(TICKET_ENV, &ticket.path)
        .spawn()
        .map_err(spawn_error)?;
    let mut quiescing = false;
    let handoff = (|| -> Result<(), HandoffError> {
        let mut stream = accept_child(&listener, &mut child, &client_key, end)?;
        ticket.remove()?;
        send(&mut stream, &server_key, end).map_err(HandoffError::Stopped)?;
        expect(&mut stream, PREPARED, end).map_err(HandoffError::Stopped)?;
        debug!(target: "irox::updater", "Update candidate initialized; quiescing running instance");
        quiescing = true;
        hooks.quiesce()?;
        remaining(end)?; // A long-running local save can consume the deadline.
        send(&mut stream, &[ACQUIRE], end).map_err(HandoffError::Stopped)?;
        let mut response = [0];
        receive(&mut stream, &mut response, end).map_err(HandoffError::Stopped)?;
        match response {
            [HEALTHY] => {}
            [BUSY] => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "candidate resources are busy",
                )
                .into())
            }
            _ => return Err(HandoffError::Stopped(invalid())),
        }
        debug!(target: "irox::updater", "Update candidate owns application resources; committing activation");
        commit()?;
        // A single-byte write is the last fallible step. Once it succeeds,
        // the new process owns the session and must survive our exit.
        send(&mut stream, &[COMMITTED], end).map_err(HandoffError::Deferred)
    })();
    if let Err(cause) = handoff {
        if let Err(stop_error) = stop(&mut child) {
            // An unresponsive child might still be before detect(). Preserve
            // its marker so it cannot mistake a failed trial for a normal boot.
            ticket.cleanup = false;
            return Err(HandoffError::Uncertain(stop_error));
        }
        if quiescing {
            hooks.resume().map_err(HandoffError::Uncertain)?;
        }
        return Err(cause);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_entry() {
        if let Some(candidate) = Candidate::detect().unwrap() {
            if let Err(error) = candidate.ready(|| Ok(())) {
                // The supervisor also runs this helper in intentional abort tests.
                assert!(
                    matches!(
                        error.kind(),
                        io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::BrokenPipe
                    ),
                    "unexpected handoff error: {error}"
                );
                return;
            }
            assert!(
                Candidate::detect().unwrap().is_none(),
                "a consumed ticket was reused"
            );
        }
    }

    #[test]
    fn coordinator_exit_aborts_even_after_resources_are_acquired() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut coordinator, _) = listener.accept().unwrap();
        let end = deadline(Duration::from_secs(5)).unwrap();
        let supervisor = std::thread::spawn(move || -> io::Result<()> {
            expect(&mut coordinator, PREPARED, end)?;
            send(&mut coordinator, &[ACQUIRE], end)?;
            expect(&mut coordinator, HEALTHY, end)
        });
        let mut acquired = false;
        let result = Candidate { stream, end }.ready(|| {
            acquired = true;
            Ok(())
        });
        supervisor.join().unwrap().unwrap();
        assert!(acquired, "the test did not reach the final commitment step");
        assert!(
            matches!(result, Err(e) if e.kind() == io::ErrorKind::UnexpectedEof),
            "candidate continued after coordinator exited"
        );
    }

    #[test]
    fn stalled_child() {
        if let Some(candidate) = Candidate::detect().unwrap() {
            std::thread::sleep(Duration::from_secs(10));
            drop(candidate);
        }
    }

    #[test]
    fn busy_child() {
        if let Some(candidate) = Candidate::detect().unwrap() {
            let result = candidate.ready(|| Err(io::ErrorKind::WouldBlock.into()));
            assert!(
                matches!(result, Err(e) if e.kind() == io::ErrorKind::WouldBlock),
                "child lost resource contention error"
            );
        }
    }

    fn child_args(test: &str) -> Vec<OsString> {
        let name = module_path!().split_once("::").unwrap().1;
        vec!["--exact".into(), format!("{name}::{test}").into()]
    }

    #[derive(Default)]
    struct Hooks {
        quiesced: bool,
        resumed: bool,
        defer: bool,
    }

    impl HandoffHooks for Hooks {
        fn quiesce(&mut self) -> io::Result<()> {
            self.quiesced = true;
            if self.defer {
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "unsaved work"));
            }
            Ok(())
        }

        fn resume(&mut self) -> io::Result<()> {
            self.resumed = true;
            Ok(())
        }
    }

    #[test]
    fn commits_only_after_child_acquires_and_survives() {
        let mut hooks = Hooks::default();
        let mut committed = false;
        launch(
            &std::env::current_exe().unwrap(),
            &child_args("child_entry"),
            Duration::from_secs(10),
            &mut hooks,
            || {
                committed = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(
            committed && hooks.quiesced && !hooks.resumed,
            "successful child did not own the session"
        );
    }

    #[test]
    fn preserves_defer_reason_and_resumes() {
        let mut hooks = Hooks {
            defer: true,
            ..Hooks::default()
        };
        let result = launch(
            &std::env::current_exe().unwrap(),
            &child_args("child_entry"),
            Duration::from_secs(10),
            &mut hooks,
            || Err(io::Error::other("deferred candidate reached commit")),
        );
        assert!(
            matches!(result, Err(HandoffError::Deferred(e)) if e.kind() == io::ErrorKind::WouldBlock),
            "the caller lost the defer reason"
        );
        assert!(
            hooks.quiesced && hooks.resumed,
            "the old app did not resume"
        );
    }

    #[test]
    fn failed_commit_stops_candidate_before_resuming() {
        let mut hooks = Hooks::default();
        let result = launch(
            &std::env::current_exe().unwrap(),
            &child_args("child_entry"),
            Duration::from_secs(10),
            &mut hooks,
            || Err(io::Error::other("disk full")),
        );
        assert!(
            matches!(result, Err(HandoffError::Deferred(e)) if e.to_string() == "disk full"),
            "lost commit failure"
        );
        assert!(
            hooks.quiesced && hooks.resumed,
            "the old app did not resume"
        );
    }

    #[test]
    fn candidate_resource_contention_preserves_release() {
        let mut hooks = Hooks::default();
        let result = launch(
            &std::env::current_exe().unwrap(),
            &child_args("busy_child"),
            Duration::from_secs(10),
            &mut hooks,
            || Err(io::Error::other("busy candidate reached commit")),
        );
        assert!(
            matches!(result, Err(HandoffError::Deferred(e)) if e.kind() == io::ErrorKind::WouldBlock),
            "resource contention suppressed a healthy candidate"
        );
        assert!(
            hooks.quiesced && hooks.resumed,
            "the old session did not resume"
        );
    }

    #[test]
    fn readiness_timeout_preserves_running_session() {
        let mut hooks = Hooks::default();
        let result = launch(
            &std::env::current_exe().unwrap(),
            &child_args("stalled_child"),
            Duration::from_millis(300),
            &mut hooks,
            || Err(io::Error::other("stalled child reached commit")),
        );
        assert!(
            matches!(result, Err(HandoffError::Stopped(e)) if e.kind() == io::ErrorKind::TimedOut),
            "a stalled candidate must time out"
        );
        assert!(
            !hooks.quiesced && !hooks.resumed,
            "old instance was disturbed"
        );
    }
}
