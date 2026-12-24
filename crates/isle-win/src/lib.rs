//! Isle on Windows: the island window, and the providers that watch the OS for it.
//! On other systems this crate is empty, so the workspace still builds and tests there.
#![cfg(windows)]

pub mod cli;
pub mod host;
pub mod probe;
pub mod provider;
pub mod providers;
pub mod shell;
pub mod util;
