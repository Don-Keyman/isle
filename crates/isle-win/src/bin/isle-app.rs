//! `isle-app`: the island itself (no console window).
//!
//!   isle-app [--config <path>] [--headless]
//!   isle-app --panic-test      panics on purpose, to check that panics reach the log
#![cfg_attr(windows, windows_subsystem = "windows")]

/// How long to wait for an island that no longer answers to be gone. It ends itself after 3 s at most.
#[cfg(windows)]
const LEAVING: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(windows)]
fn main() {
    use isle_core::app::App;
    use isle_core::config::Config;
    use std::time::{Duration, Instant};
    use isle_win::{host, host::Host, provider::Sink, shell};

    // (not `args()`, which panics on an argument that is not Unicode, as a path can be)
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let flag = |name: &str| args.iter().any(|arg| arg == name);

    if flag("--panic-test") {
        host::init_logging();
        panic!("this panic was asked for with --panic-test");
    }
    if let Some(problem) = host::profile_problem() {
        eprintln!("isle-app: {problem}");
        std::process::exit(2);
    }
    let started = Instant::now();
    while !host::first_instance() {
        // Already running in this session: starting it again means "show me the island".
        let Err(why) = host::toggle_running() else { std::process::exit(0) };
        // Or it is just leaving (`isle quit`, then a new start): then its place is free in a moment.
        if started.elapsed() > LEAVING {
            host::init_logging();
            log::warn!("an island is already running, but starting another did not toggle it: {why}");
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let (sink, events) = Sink::channel();
    let host = Host::new(sink.clone());
    let mut env = host.env();
    if let Some(path) = args.iter().position(|arg| arg == "--config").and_then(|i| args.get(i + 1)) {
        env.config_path = Some(path.into());
    }
    let config = env.config_path.as_deref().map(Config::load).unwrap_or_default();
    let app = App::new(config, env);
    let code = if flag("--headless") {
        host::run_headless(app, host, sink, events)
    } else {
        shell::run(app, host, sink, events)
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {}
