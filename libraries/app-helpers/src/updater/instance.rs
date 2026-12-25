// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use super::store::{acquire_lock, private_root};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// Outcome of starting another instance for this installation.
pub enum InstanceClaim {
    /// Hold the guard while this process owns the application UI and its data.
    Primary(PrimaryInstance),
    /// The primary has been asked to bring its window to the foreground.
    Secondary,
}

/// Exclusive foreground instance. Dropping the guard (or exiting the process)
/// releases the OS lock. Pending focus requests survive a restart handoff.
pub struct PrimaryInstance {
    _lock: File,
    focus_request: PathBuf,
}

impl PrimaryInstance {
    /// Poll from the application's event loop. Multiple launches before the
    /// next poll coalesce into one focus request. The host raises its own UI.
    pub fn take_focus_request(&self) -> io::Result<bool> {
        match fs::remove_file(&self.focus_request) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Claim the application's foreground instance or request focus for its owner.
/// Supply the same private per-user update root to each invocation. This lock
/// is independent of update transactions. A trial child waits for permission
/// to take ownership before calling this function.
pub fn claim_instance(root: &Path) -> io::Result<InstanceClaim> {
    let root = private_root(root)?;
    match claim_at(&root) {
        Ok(primary) => Ok(InstanceClaim::Primary(primary)),
        Err(error) if error.kind() == ErrorKind::WouldBlock => {
            match File::create_new(root.join("instance.focus")) {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            Ok(InstanceClaim::Secondary)
        }
        Err(error) => Err(error),
    }
}

/// A handoff participant claims ownership without emitting a focus request if
/// the old application still owns the guard.
pub(super) fn acquire_primary(root: &Path) -> io::Result<PrimaryInstance> {
    claim_at(&private_root(root)?)
}

fn claim_at(root: &Path) -> io::Result<PrimaryInstance> {
    Ok(PrimaryInstance {
        _lock: acquire_lock(&root.join("instance.lock"))?,
        focus_request: root.join("instance.focus"),
    })
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn)] // Assertions report contract failures; ? preserves I/O diagnostics.
mod tests {
    use super::*;

    #[test]
    fn secondary_launches_queue_focus_for_primary_and_survive_handoff() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let root = temp.get_path().join("store");
        let InstanceClaim::Primary(primary) = claim_instance(&root)? else {
            return Err(io::Error::other("first launch must own the instance"));
        };
        assert!(
            !primary.take_focus_request()?,
            "first launch has no focus request"
        );
        assert!(
            matches!(acquire_primary(&root), Err(e) if e.kind() == ErrorKind::WouldBlock),
            "handoff cannot acquire an owned instance"
        );
        assert!(
            !primary.take_focus_request()?,
            "handoff attempt must not request focus"
        );
        for _ in 0..2 {
            assert!(
                matches!(claim_instance(&root)?, InstanceClaim::Secondary),
                "later invocations must notify the primary"
            );
        }
        assert!(
            primary.take_focus_request()?,
            "primary must receive the focus request"
        );
        assert!(
            !primary.take_focus_request()?,
            "focus requests must coalesce"
        );
        assert!(
            matches!(claim_instance(&root)?, InstanceClaim::Secondary),
            "later invocations must notify the primary"
        );
        drop(primary);
        let InstanceClaim::Primary(successor) = claim_instance(&root)? else {
            return Err(io::Error::other("successor must acquire the released lock"));
        };
        assert!(
            successor.take_focus_request()?,
            "successor must inherit the queued focus request"
        );
        Ok(())
    }
}
