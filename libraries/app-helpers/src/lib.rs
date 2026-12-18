// SPDX-License-Identifier: MIT
// Copyright 2025-2026 IROX Contributors
//

//!
//! Application Helpers Toolkit, by IROX
//!

#![forbid(unsafe_code)]
#![warn(clippy::alloc_instead_of_core)]
#![warn(clippy::std_instead_of_alloc)]
#![warn(clippy::std_instead_of_core)]

#[cfg(all(feature = "desktop-updater", not(target_arch = "wasm32")))]
extern crate alloc;

mod args;
mod manifest;
mod pgp;
#[cfg(all(feature = "desktop-updater", not(target_arch = "wasm32")))]
pub mod updater;

pub mod cli;
pub mod commit_messages;
mod error;
mod os;

pub use args::*;
pub use error::*;
pub use manifest::*;
pub use os::*;
