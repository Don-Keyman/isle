//! Isle core: everything that does not touch the operating system.
//!
//! The platform layer feeds [`sys::SysEvent`]s in and executes the [`sys::Command`]s
//! that come out. That is the whole contract, so the core runs headless in tests and
//! in the `isle-sim` simulator, on any OS.

pub mod app;
pub mod color;
pub mod config;
pub mod dsp;
pub mod geom;
pub mod gfx;
pub mod image;
pub mod ipc;
pub mod modules;
pub mod scrape;
pub mod shell;
pub mod sim;
pub mod spring;
pub mod sys;
pub mod ui;
