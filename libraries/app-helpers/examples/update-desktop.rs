// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Runnable integration example. Only the example loads trust material from
//! fixture paths. Embed the trust root, release credentials and publisher pins in a shipped app.

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use core::time::Duration;
    use irox_app_helpers::updater::{
        Candidate, CheckOutcome, HandoffHooks, InstanceClaim, LaunchOutcome, PrimaryInstance,
        UpdateConfig, UpdateEvent, Updater, BUILD_TARGET,
    };
    use irox_log::log::{info, warn, Level};
    use std::ffi::OsString;
    use std::fs;
    use std::io;
    use std::path::PathBuf;

    fn setting(name: &str) -> io::Result<OsString> {
        std::env::var_os(name)
            .ok_or_else(|| io::Error::other(format!("missing example setting {name}")))
    }

    fn application_started() -> io::Result<()> {
        let executable = std::env::current_exe()?;
        info!("Application running at {}", executable.display());
        if let Some(marker) = std::env::var_os("IROX_EXAMPLE_MARKER") {
            fs::write(marker, executable.to_string_lossy().as_bytes())?;
        }
        Ok(())
    }

    fn fingerprint<const N: usize>(text: &str) -> io::Result<[u8; N]> {
        if text.len() != 2 * N || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid full fingerprint",
            ));
        }
        irox_tools::hex::try_from_hex_str(text).map_err(io::Error::other)
    }

    fn configure() -> io::Result<Updater> {
        let pgp_fingerprint =
            std::env::var("IROX_EXAMPLE_PGP_FINGERPRINT").map_err(io::Error::other)?;
        let publishers = std::env::var("IROX_EXAMPLE_PUBLISHER_SHA256")
            .ok()
            .map(|s| fingerprint::<32>(&s))
            .transpose()?
            .into_iter()
            .collect();
        let config = UpdateConfig {
            app_id: "com.example.app".into(),
            channel: "stable".into(),
            target: BUILD_TARGET.into(),
            running_sequence: 1,
            repository: std::env::var("IROX_EXAMPLE_REPOSITORY").map_err(io::Error::other)?,
            trusted_root: fs::read(setting("IROX_EXAMPLE_ROOT")?)?,
            openpgp_certificates: fs::read(setting("IROX_EXAMPLE_PGP_CERT")?)?,
            openpgp_fingerprints: vec![fingerprint::<20>(&pgp_fingerprint)?],
            windows_publishers: publishers,
            max_download_bytes: 512 * 1024 * 1024,
            handoff_timeout: Duration::from_secs(20),
        };
        let updater = match std::env::var_os("IROX_EXAMPLE_STATE") {
            Some(base) => Updater::in_directory(config, &PathBuf::from(base))?,
            None => Updater::new(config)?,
        };
        Ok(updater.with_observer(|event| match event {
            UpdateEvent::Available(release) => {
                info!("Update available: downloading {}", release.version)
            }
            UpdateEvent::ReadyOnRestart(release) => {
                info!("{} is ready on restart", release.version)
            }
            UpdateEvent::Recovered(release) => {
                warn!("Recovered after unsuccessful launch of {}", release.version)
            }
            _ => {}
        }))
    }

    struct Session<'a> {
        updater: &'a Updater,
        primary: Option<PrimaryInstance>,
    }

    impl HandoffHooks for Session<'_> {
        fn quiesce(&mut self) -> io::Result<()> {
            // A GUI should save open work before releasing the instance and data locks.
            self.primary = None;
            Ok(())
        }

        fn resume(&mut self) -> io::Result<()> {
            if self.primary.is_none() {
                self.primary = Some(self.updater.acquire_handoff_instance()?);
            }
            Ok(())
        }
    }

    fn stage(updater: &Updater) -> io::Result<CheckOutcome> {
        updater
            .check_in_background()?
            .join()
            .map_err(|_| io::Error::other("update worker panicked"))?
    }

    pub(super) fn run() -> io::Result<()> {
        let candidate = Candidate::detect()?;
        irox_log::init_console_level(Level::Info);
        let updater = configure()?;
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let command = args.first().and_then(|s| s.to_str()).unwrap_or("run");
        match command {
            "stage" => return stage(&updater).map(|_| ()),
            "launch" | "run" => {}
            _ => return Err(io::Error::other("expected run, stage or launch")),
        }

        let mut session = Session {
            updater: &updater,
            primary: None,
        };
        if let Some(candidate) = candidate {
            // Load settings and initialize in standby. Acquire UI/data ownership
            // during ready(), then enter the app after the launcher commits.
            candidate.ready(|| session.resume())?;
        } else {
            match updater.claim_instance()? {
                InstanceClaim::Primary(primary) => session.primary = Some(primary),
                InstanceClaim::Secondary => return Ok(()),
            }
            if updater.launch_cached(&args, &mut session)? == LaunchOutcome::HandedOff {
                return Ok(());
            }
        }

        if command == "run" {
            match stage(&updater) {
                Ok(CheckOutcome::ReadyOnRestart(_)) => {
                    // The example has no open documents and can switch immediately.
                    if updater.launch_cached(&args, &mut session)? == LaunchOutcome::HandedOff {
                        return Ok(());
                    }
                }
                Err(error) => warn!("Checking for an update failed: {error}"),
                _ => {}
            }
        }
        application_started()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::io::Result<()> {
    desktop::run()
}

#[cfg(target_arch = "wasm32")]
fn main() {}
