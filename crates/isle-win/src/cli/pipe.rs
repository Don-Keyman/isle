//! `isle pipe`: passes its input on unchanged and shows the progress it finds in it.

use super::options::{fields, Options};
use super::progress::Tracker;
use super::report::{interrupted, Report};
use serde_json::{Map, Value};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::AsHandle;

pub fn run(args: &[String]) -> Result<i32, String> {
    let options = Options::parse(args, &["title=", "icon=", "id="])?;
    options.exactly([])?;
    let mut start = Map::from_iter([
        ("id".to_string(), Value::from(format!("pipe-{}", std::process::id()))),
        ("title".to_string(), "Working".into()),
    ]);
    start.extend(fields(&options)?);

    let report = Report::start(start);
    // Ctrl+C does not stop the copy: it normally ends the program that writes, and so the input.
    let copied = copy(&report);
    let (code, result) = outcome(&copied, interrupted());
    if let (1, Err(e)) = (code, &copied) {
        eprintln!("isle pipe: {e}");
    }
    report.end(result, None);
    Ok(code)
}

/// The exit code, and how the activity ends.
fn outcome(copied: &io::Result<()>, interrupted: bool) -> (i32, &'static str) {
    match copied {
        Ok(()) if interrupted => (0, "cancel"),
        Ok(()) => (0, "ok"),
        // Whoever read our output has seen enough.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => (0, "cancel"),
        Err(_) => (1, "fail"),
    }
}

fn copy(report: &Report) -> io::Result<()> {
    // As files, because the standard streams refuse bytes that are not UTF-8 when they are
    // a console, and keep output back until a line is complete.
    let mut input = File::from(io::stdin().as_handle().try_clone_to_owned()?);
    let mut output = File::from(io::stdout().as_handle().try_clone_to_owned()?);
    let mut tracker = Some(Tracker::default());
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let chunk = match input.read(&mut buffer)? {
            0 => return Ok(()),
            length => &buffer[..length],
        };
        output.write_all(chunk)?;
        output.flush()?;
        let progress = tracker.as_mut().and_then(|tracker| tracker.read(chunk));
        if progress.is_some_and(|value| !report.progress(value)) {
            tracker = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_the_copy_went_decides_how_the_activity_ends() {
        let broke = |kind: io::ErrorKind| Err(io::Error::from(kind));
        assert_eq!(outcome(&Ok(()), false), (0, "ok"));
        assert_eq!(outcome(&Ok(()), true), (0, "cancel"));
        for interrupted in [false, true] {
            assert_eq!(outcome(&broke(io::ErrorKind::BrokenPipe), interrupted), (0, "cancel"));
            assert_eq!(outcome(&broke(io::ErrorKind::StorageFull), interrupted), (1, "fail"));
        }
    }
}
