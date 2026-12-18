// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use super::Release;
use irox_tools::fs::TempFilePath;
use irox_tools::hash::SHA256;
use irox_tools::hex::to_hex_str_lower;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

const STATE_LIMIT: u64 = 64 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub current: Option<Release>,
    pub pending: Option<Release>,
    pub previous: Option<Release>,
    pub trial: Option<Release>,
    pub failed: Option<Release>,
    pub highest: u64,
    pub highest_digest: Option<[u8; 32]>,
}

/// One exclusive updater transaction. Always acquire a fresh store for an
/// independent transaction. A child process must not acquire the lock to signal
/// that its trial succeeded. The OS releases the lock if the launcher crashes.
pub(super) struct Store {
    root: PathBuf,
    _lock: File,
}

impl Store {
    /// The caller supplies a dedicated directory under a trusted per-user
    /// parent. On Windows, this directory must inherit a private user ACL.
    pub fn open(root: &Path) -> io::Result<Self> {
        Self::open_with(root, false)
    }

    /// Ordinary invocations wait for any ongoing handoff to finish before
    /// trying to acquire the application instance. Handoff participants must
    /// bypass this gate, as the launcher already holds it.
    pub fn wait_open(root: &Path) -> io::Result<Self> {
        Self::open_with(root, true)
    }

    fn open_with(root: &Path, wait: bool) -> io::Result<Self> {
        let root = private_root(root)?;
        let lock = lock_file(&root.join("lock"), wait)?;
        private_dir(&root.join("versions"))?;
        Ok(Self { root, _lock: lock })
    }

    pub fn read(&self) -> io::Result<State> {
        let path = self.root.join("state.json");
        if !check_file_if_present(&path)? {
            return Ok(State::default());
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(STATE_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > STATE_LIMIT {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "update state exceeds size limit",
            ));
        }
        serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
    }

    /// On an I/O error, callers must re-read under the lock: publication may
    /// have happened before the filesystem reported its final flush failure.
    pub fn write(&self, state: &State) -> io::Result<()> {
        let bytes = serde_json::to_vec(state).map_err(io::Error::other)?;
        if bytes.len() as u64 > STATE_LIMIT {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "update state exceeds size limit",
            ));
        }
        replace_file(&self.root, &self.root.join("state.json"), |file| {
            file.write_all(&bytes)
        })
    }

    /// Paths use only a fixed-size, locally encoded digest. Display names and
    /// version strings from the repository never become path components.
    pub fn executable(&self, release: &Release) -> PathBuf {
        let name = to_hex_str_lower(&release.sha256);
        self.root
            .join("versions")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }

    /// Missing, replaced and damaged images may be downloaded again. Other
    /// I/O errors are transient and must leave release selection unchanged.
    pub fn cached_matches(&self, release: &Release) -> io::Result<bool> {
        match file_digest(&self.executable(release)) {
            Ok(digest) => Ok(digest == release.sha256),
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// After committing state, remove unreferenced cached images on a best-effort
    /// basis. A running Windows image may only become removable on a later launch.
    pub fn prune(&self, state: &State) {
        let keep: Vec<_> = [
            &state.current,
            &state.pending,
            &state.previous,
            &state.trial,
            &state.failed,
        ]
        .into_iter()
        .filter_map(Option::as_ref)
        .map(|release| self.executable(release))
        .collect();
        let Ok(entries) = fs::read_dir(self.root.join("versions")) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(digest) = name
                .to_str()
                .and_then(|name| name.strip_suffix(std::env::consts::EXE_SUFFIX))
            else {
                continue;
            };
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                continue;
            }
            let path = entry.path();
            if !keep.contains(&path) && matches!(check_file_if_present(&path), Ok(true)) {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// The caller has verified signatures on the artifact and metadata. Verify
    /// the exact bytes copied into this installation before publishing a path.
    pub fn stage(&self, artifact: &Path, release: &Release) -> io::Result<()> {
        let path = self.executable(release);
        if self.cached_matches(release)? {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let cached = File::open(&path)?;
                if cached.metadata()?.permissions().mode() & 0o7777 != 0o500 {
                    cached.set_permissions(fs::Permissions::from_mode(0o500))?;
                    cached.sync_all()?;
                }
            }
            return Ok(());
        }
        let directory = self.root.join("versions");
        replace_file(&directory, &path, |file| {
            if copy_and_hash(artifact, file)? != release.sha256 {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "candidate digest mismatch",
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(0o500))?;
            }
            Ok(())
        })
    }
}

/// Create a temporary file in a trusted directory and retain cleanup ownership
/// separately from the open handle. Close the writer before native signature
/// verification. The name only prevents collisions and has no security role.
pub(super) fn private_tempfile(directory: &Path, suffix: &str) -> io::Result<(File, TempFilePath)> {
    if !suffix
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.')
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "invalid update file suffix",
        ));
    }
    let path = directory.join(format!(
        ".update-{}{suffix}",
        irox_tools::uuid::UUID::new_random()
    ));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path)?;
    Ok((file, TempFilePath::from(path)))
}

pub(super) fn file_digest(path: &Path) -> io::Result<[u8; 32]> {
    if !check_file_if_present(path)? {
        return Err(io::Error::new(
            ErrorKind::NotFound,
            "cached executable is missing",
        ));
    }
    copy_and_hash(path, &mut io::sink())
}

fn copy_and_hash<W: Write>(path: &Path, out: &mut W) -> io::Result<[u8; 32]> {
    let mut input = BufReader::new(File::open(path)?);
    let mut digest = SHA256::new();
    loop {
        let bytes = input.fill_buf()?;
        if bytes.is_empty() {
            return Ok(digest.finish());
        }
        out.write_all(bytes)?;
        digest.write(bytes);
        let consumed = bytes.len();
        input.consume(consumed);
    }
}

pub(super) fn private_root(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    private_dir(&path)?;
    fs::canonicalize(path)
}

pub(super) fn acquire_lock(path: &Path) -> io::Result<File> {
    lock_file(path, false)
}

fn lock_file(path: &Path, wait: bool) -> io::Result<File> {
    check_file_if_present(path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    if wait {
        file.lock()?;
    } else {
        file.try_lock()?;
    }
    Ok(file)
}

fn create_directories(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            ErrorKind::InvalidInput,
            "update store has no parent directory",
        )
    })?;
    create_directories(parent)?;
    let mut builder = fs::DirBuilder::new();
    // Each new directory is published separately so its parent can be flushed.
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists && path.is_dir() => {}
        Err(error) => return Err(error),
    }
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn private_dir(path: &Path) -> io::Result<()> {
    create_directories(path)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "update store requires an ordinary directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "update store must be accessible only to its owner",
            ));
        }
    }
    Ok(())
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT also covers directory junctions.
        metadata.file_attributes() & 0x0400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub(super) fn check_file_if_present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !is_link(&metadata) => Ok(true),
        Ok(_) => Err(io::Error::new(
            ErrorKind::InvalidData,
            "expected an ordinary update store file",
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Flush the contents before the same-directory rename. A fixed scratch name
/// bounds disk usage after interruption. The store lock serializes its owners.
pub(super) fn replace_file<F: FnOnce(&mut File) -> io::Result<()>>(
    directory: &Path,
    destination: &Path,
    write: F,
) -> io::Result<()> {
    let temporary = directory.join(".update-partial");
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = result.and_then(|()| fs::rename(&temporary, destination)) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    // Rust's portable rename atomically replaces the name. Unix also exposes
    // a directory fsync. Windows std does not expose write-through rename.
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn)] // Assertions report contract failures; ? preserves I/O diagnostics.
mod tests {
    use super::*;

    fn release(bytes: &[u8]) -> Release {
        Release {
            version: "../display-only".to_owned(),
            sequence: 8,
            sha256: SHA256::new().hash(bytes),
        }
    }

    #[test]
    fn ordinary_launch_waits_for_active_transaction() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let root = temp.get_path().join("updates");
        let active = Store::open(&root)?;
        let (started, waiting) = std::sync::mpsc::channel();
        let other = std::thread::spawn(move || {
            started.send(()).unwrap();
            Store::wait_open(&root)?.read()
        });
        waiting.recv().map_err(io::Error::other)?;
        active.write(&State {
            highest: 14,
            ..State::default()
        })?;
        drop(active);
        assert_eq!(
            other
                .join()
                .map_err(|_| io::Error::other("launch thread panicked"))??
                .highest,
            14
        );
        Ok(())
    }

    #[test]
    fn prune_retains_referenced_images_and_unrelated_files() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let store = Store::open(&temp.get_path().join("updates"))?;
        let state = State {
            current: Some(release(b"current")),
            pending: Some(release(b"pending")),
            previous: Some(release(b"previous")),
            trial: Some(release(b"trial")),
            failed: Some(release(b"failed")),
            ..State::default()
        };
        let mut kept = vec![
            store.root.join("versions").join(".ticket"),
            store.root.join("external-data"),
        ];
        for image in [
            &state.current,
            &state.pending,
            &state.previous,
            &state.trial,
            &state.failed,
        ]
        .into_iter()
        .flatten()
        {
            kept.push(store.executable(image));
        }
        for path in &kept {
            fs::write(path, b"keep")?;
        }
        let directory = store.executable(&release(b"directory of unrelated data"));
        fs::create_dir_all(&directory)?;
        let stale = store.executable(&release(b"retired"));
        fs::write(&stale, b"reclaim")?;
        store.prune(&state);
        assert!(!stale.exists(), "unreferenced cached image must be removed");
        assert!(directory.is_dir(), "only ordinary files may be pruned");
        for path in kept {
            assert_eq!(fs::read(path)?, b"keep");
        }
        Ok(())
    }

    #[test]
    fn interrupted_state_write_keeps_old_record_and_allows_retry() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let root = temp.get_path().join("updates");
        let store = Store::open(&root)?;
        assert!(
            store.read()?.current.is_none(),
            "fresh store has no release"
        );
        let state = State {
            highest: 8,
            highest_digest: Some([2; 32]),
            ..State::default()
        };
        store.write(&state)?;
        assert!(
            matches!(Store::open(&root), Err(e) if e.kind() == ErrorKind::WouldBlock),
            "another transaction must not interleave with this one"
        );
        fs::write(root.join(".update-partial"), b"interrupted")?;
        drop(store);
        let store = Store::open(&root)?;
        assert_eq!(store.read()?.highest_digest, Some([2; 32]));
        store.write(&State {
            highest: 9,
            ..state
        })?;
        assert_eq!(store.read()?.highest, 9);
        fs::write(root.join("state.json"), b"{")?;
        assert!(
            store.read().is_err(),
            "corruption must not reset the high-water mark"
        );
        Ok(())
    }

    #[test]
    fn stages_only_matching_content_and_repairs_damaged_copy() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let root = temp.get_path().join("updates");
        let store = Store::open(&root)?;
        let source = temp.get_path().join("source");
        let expected = release(b"release");
        let installed = store.executable(&expected);
        assert_eq!(
            installed.parent(),
            Some(fs::canonicalize(root.join("versions"))?.as_path())
        );
        fs::write(&source, b"wrong")?;
        assert!(
            store.stage(&source, &expected).is_err(),
            "digest mismatch must fail"
        );
        assert!(
            !installed.exists(),
            "failed checks must not publish the executable"
        );
        fs::write(&source, b"release")?;
        fs::write(&installed, b"damaged cached file")?;
        store.stage(&source, &expected)?;
        assert_eq!(fs::read(&installed)?, b"release");
        store.stage(&source, &expected)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(installed)?.permissions().mode() & 0o777, 0o500);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn cached_files_cannot_redirect_hashing_to_links_or_special_files() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let target = temp.get_path().join("other");
        fs::write(&target, b"unrelated")?;
        let link = temp.get_path().join("redirect");
        std::os::unix::fs::symlink(&target, &link)?;
        assert!(
            matches!(file_digest(&link), Err(e) if e.kind() == ErrorKind::InvalidData),
            "cached executable digest must not follow symlinks"
        );
        let socket = temp.get_path().join("socket");
        let _listener = std::os::unix::net::UnixListener::bind(&socket)?;
        assert!(
            matches!(file_digest(&socket), Err(e) if e.kind() == ErrorKind::InvalidData),
            "digest must refuse non-regular files before opening them"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_store_directory() -> io::Result<()> {
        let temp = irox_tools::fs::TempDirPath::new_temp_dir()?;
        let link = temp.get_path().join("redirect");
        std::os::unix::fs::symlink(temp.get_path(), &link)?;
        assert!(
            Store::open(&link).is_err(),
            "updater must not follow a store redirection"
        );
        Ok(())
    }
}
