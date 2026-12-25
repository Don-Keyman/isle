//! Live Activities from the command line: `isle activity`, `notify`, `ask`, `run`, `pipe` and `timer`.
//! What goes over the pipe is described in `docs/LIVE-ACTIVITIES.md`.
//!
//! Exit codes: 0 done, 1 Isle said no or did not answer, 2 bad usage, 3 Isle is not running. `run`
//! returns the exit code of its command instead, or 127 if that could not be started. `ask` returns
//! 1 also when nobody answered its question, and then prints nothing.

mod options;
mod pipe;
mod progress;
mod question;
mod report;
mod run;

use crate::host::client_call_to;
use isle_core::ipc::{Request, Response};
use options::{fields, Options};
use serde_json::{json, Map, Value};
use std::io::{self, Write};

/// Runs one of the commands above; `args[0]` is its name.
pub fn run(args: &[String]) -> i32 {
    let Some((command, args)) = args.split_first() else { return usage("missing command") };
    let code = match command.as_str() {
        "activity" => activity(args),
        "notify" => notify(args),
        "ask" => question::run(args),
        "run" => run::run(args),
        "pipe" => pipe::run(args),
        "timer" => timer(args),
        other => Err(format!("unknown command: {other}")),
    };
    code.unwrap_or_else(|problem| usage(&problem))
}

fn usage(problem: &str) -> i32 {
    eprintln!("isle: {problem}\nRun 'isle help' to see the commands.");
    2
}

/// The options that describe an activity.
const LOOK: [&str; 7] = ["subtitle=", "progress=", "indeterminate", "icon=", "color=", "eta=", "priority="];

/// Err is a usage error, here and in the other commands; Ok is the exit code.
fn activity(args: &[String]) -> Result<i32, String> {
    let Some((cmd, args)) = args.split_first() else {
        return Err("missing argument: start, update, end, list or clear".into());
    };
    let sent = match cmd.as_str() {
        "start" => {
            let options = Options::parse(args, &LOOK)?;
            let [id, title] = options.exactly(["id", "title"])?;
            send("activities", cmd, with(fields(&options)?, json!({ "id": id, "title": title })))
        }
        "update" => {
            let options = Options::parse(args, &[&LOOK[..], &["title="]].concat())?;
            let [id] = options.exactly(["id"])?;
            send("activities", cmd, with(fields(&options)?, json!({ "id": id })))
        }
        "end" => {
            let options = Options::parse(args, &["ok", "fail", "cancel", "message="])?;
            let [id] = options.exactly(["id"])?;
            send("activities", cmd, with(fields(&options)?, json!({ "id": id })))
        }
        "list" | "clear" => {
            Options::parse(args, &[])?.exactly([])?;
            send("activities", cmd, Value::Null)
        }
        other => return Err(format!("unknown command: activity {other}")),
    };
    Ok(finish(sent.map(|data| {
        for activity in data["activities"].as_array().into_iter().flatten() {
            print(&list_line(activity));
        }
    })))
}

/// One activity as `isle activity list` prints it: id, progress and title, with tabs between.
fn list_line(activity: &Value) -> String {
    let text = |key: &str| activity[key].as_str().unwrap_or_default().to_string();
    let progress = activity["progress"].as_f64().map_or("-".into(), percent);
    [text("id"), progress, text("title")].join("\t")
}

/// Rounded down, as the pill does: 100% is only what is really finished. (The little that is added
/// makes up for the noise in a value such as 0.29.)
fn percent(fraction: f64) -> String {
    format!("{}%", (fraction * 100.0 + 1e-4).floor())
}

/// A line of output. Whoever read it may have left, as `more` does, and that is no reason to panic.
pub fn print(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
}

fn notify(args: &[String]) -> Result<i32, String> {
    let options = Options::parse(args, &["icon=", "color=", "seconds="])?;
    let what = match options.words[..] {
        [title] => json!({ "title": title }),
        _ => {
            let [title, body] = options.exactly(["title", "body"])?;
            json!({ "title": title, "body": body })
        }
    };
    Ok(finish(send("activities", "notify", with(fields(&options)?, what)).map(drop)))
}

fn timer(args: &[String]) -> Result<i32, String> {
    let options = Options::parse(args, &[])?;
    let Some((duration, label)) = options.words.split_first() else {
        return Err("missing argument: duration".into());
    };
    let mut args = json!({ "seconds": options::duration(duration)? });
    if !label.is_empty() {
        args["label"] = label.join(" ").into();
    }
    // Pausing and cancelling take the id.
    Ok(finish(send("timers", "start", args).map(|data| {
        if let Some(id) = data["id"].as_u64() {
            print(&id.to_string());
        }
    })))
}

/// Adds the keys of the object `more` to `fields`, replacing those already there.
fn with(mut fields: Map<String, Value>, more: Value) -> Value {
    if let Value::Object(more) = more {
        fields.extend(more);
    }
    Value::Object(fields)
}

/// Why a request did not work.
pub enum Failure {
    NotRunning,
    /// The island's answer, and its process.
    Refused(String, u32),
    /// The connection broke, or no answer came.
    Broken(String),
}

impl Failure {
    /// Says why on the error output and gives the exit code: every command has the same for the same.
    pub fn report(&self) -> i32 {
        let (code, why) = match self {
            Failure::NotRunning => (3, "Isle is not running"),
            Failure::Refused(why, _) | Failure::Broken(why) => (1, why.as_str()),
        };
        eprintln!("isle: {why}");
        code
    }
}

/// Sends one request and gives the answer, whatever that is, and the island's process.
pub fn ask(target: &str, cmd: &str, args: Value) -> Result<(Response, u32), Failure> {
    client_call_to(&Request::new(target, cmd, args)).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Failure::NotRunning,
        _ => Failure::Broken(e.to_string()),
    })
}

/// The same, but a refusal is a failure too.
fn send_to(target: &str, cmd: &str, args: Value) -> Result<(Value, u32), Failure> {
    match ask(target, cmd, args)? {
        (response, island) if response.ok => Ok((response.data, island)),
        (response, island) => {
            Err(Failure::Refused(response.error.unwrap_or_else(|| "Isle refused".into()), island))
        }
    }
}

/// Sends one request and gives the data of the answer.
pub fn send(target: &str, cmd: &str, args: Value) -> Result<Value, Failure> {
    send_to(target, cmd, args).map(|(data, _)| data)
}

fn finish(sent: Result<(), Failure>) -> i32 {
    sent.map_or_else(|failure| failure.report(), |()| 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_percentages_are_rounded_down() {
        for (fraction, shown) in [(0.996, "99%"), (0.29, "29%"), (1.0, "100%"), (0.0, "0%"), (0.42f32 as f64, "42%")] {
            assert_eq!(percent(fraction), shown);
        }
    }

    #[test]
    fn listed_activities_show_id_progress_and_title() {
        let line = list_line(&json!({ "id": "a", "title": "Building", "progress": 0.42, "elapsed": 3 }));
        assert_eq!(line, "a\t42%\tBuilding");
        assert_eq!(list_line(&json!({ "id": "b", "title": "Waiting", "progress": null })), "b\t-\tWaiting");
    }
}
