// SPDX-License-Identifier: MIT
// Copyright 2025 IROX Contributors
//

cfg_windows! {
    pub mod win;
}
pub mod proc;
use irox_tools::cfg_windows;
use std::path::PathBuf;

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum OperatingSystem {
    Wasm,
    Windows,
    Linux,
    Other(&'static str),
}

impl OperatingSystem {
    pub const fn identify_by_target() -> Self {
        if cfg!(target_arch = "wasm32") {
            OperatingSystem::Wasm
        } else if cfg!(target_os = "windows") {
            OperatingSystem::Windows
        } else if cfg!(target_os = "linux") {
            OperatingSystem::Linux
        } else {
            OperatingSystem::Other(std::env::consts::OS)
        }
    }

    /// Home of the current OS user. Foreign targets and WebAssembly have no
    /// local home in the current process.
    pub fn home_dir(&self) -> Option<PathBuf> {
        if *self == Self::Wasm || *self != Self::identify_by_target() {
            return None;
        }
        std::env::home_dir().filter(|home| home.is_absolute())
    }

    /// Per-user, non-roaming application data on the running operating system.
    pub fn appdata_local(&self) -> Option<PathBuf> {
        if *self != Self::identify_by_target() {
            return None;
        }
        let absolute_env = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
        };
        match self {
            Self::Windows => absolute_env("LOCALAPPDATA").or_else(|| {
                self.home_dir()
                    .map(|home| home.join("AppData").join("Local"))
            }),
            Self::Other("macos") => self
                .home_dir()
                .map(|home| home.join("Library").join("Application Support")),
            Self::Linux | Self::Other(_) if cfg!(unix) => {
                absolute_env("XDG_DATA_HOME").or_else(|| {
                    self.home_dir()
                        .map(|home| home.join(".local").join("share"))
                })
            }
            _ => None,
        }
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum ShellFolder {
    Cache,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Home,
    Screenshots,

    AppDataLocal,
    AppDataRoaming,
}

impl ShellFolder {
    pub fn get_path(&self) -> Option<PathBuf> {
        let os = OperatingSystem::identify_by_target();
        match self {
            ShellFolder::Home => {
                return os.home_dir();
            }
            ShellFolder::AppDataLocal => {
                return os.appdata_local();
            }
            _ => {}
        }
        None
    }
}
