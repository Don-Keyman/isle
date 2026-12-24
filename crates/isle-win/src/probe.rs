//! `isle probe <provider> [seconds] [command-json ...]`
//!
//! Runs one provider against the real machine and prints what it reports. This is how
//! providers are tested on Windows. Commands are JSON forms of `isle_core::sys::Command`,
//! e.g. `"{\"SetVolume\":0.31}"`, and are sent a third of the way through the run so the
//! initial state prints first. Set ISLE_PROBE_FULL=1 for untruncated, pretty-printed events.

use crate::provider::Sink;
use crate::providers::REGISTRY;
use isle_core::sys::Command;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

pub fn run(args: &[String]) -> i32 {
    let names = || REGISTRY.iter().map(|e| e.name).collect::<Vec<_>>().join(", ");
    let Some(name) = args.first() else {
        eprintln!("usage: isle probe <provider> [seconds] [command-json ...]\nproviders: {}", names());
        return 2;
    };
    let Some(entry) = REGISTRY.iter().find(|e| e.name == name) else {
        eprintln!("unknown provider {name:?}. providers: {}", names());
        return 2;
    };
    let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3.0);
    let mut commands = Vec::new();
    for text in args.iter().skip(2) {
        match serde_json::from_str::<Command>(text) {
            Ok(c) => commands.push(c),
            Err(e) => {
                eprintln!("bad command {text:?}: {e}");
                return 2;
            }
        }
    }
    let full = std::env::var_os("ISLE_PROBE_FULL").is_some();

    let (sink, events) = Sink::channel();
    let mut provider = match (entry.start)(sink) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{name}: start failed: {e}");
            return 1;
        }
    };
    let start = Instant::now();
    let mut count = 0;
    loop {
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed >= secs {
            break;
        }
        if elapsed >= secs / 3.0 {
            for c in commands.drain(..) {
                println!("[{elapsed:7.2}s] --> {c:?}");
                provider.command(&c);
            }
        }
        match events.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => {
                count += 1;
                if full {
                    println!("[{elapsed:7.2}s] {ev:#?}");
                } else {
                    let line: String = format!("{ev:?}").chars().take(600).collect();
                    println!("[{elapsed:7.2}s] {line}");
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(provider);
    println!("probe {name}: {count} events in {:.1}s", start.elapsed().as_secs_f64());
    0
}
