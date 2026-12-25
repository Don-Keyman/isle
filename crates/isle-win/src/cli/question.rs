//! `isle ask`: puts a question with buttons on the island and prints the label of the one
//! that is clicked.

use super::options::{duration, fields, Options};
use super::report::{catch_interrupts, interrupted};
use super::{print, send, with, Failure};
use serde_json::{json, Map, Value};
use std::thread;
use std::time::{Duration, Instant};

/// How often the island is asked for the answer. A click should feel immediate, and one
/// poll is one small request.
const POLL: Duration = Duration::from_millis(250);
/// How long the command waits for an island that has gone to start again. An update takes a
/// few seconds, and a script should not hang for long on an island that was quit for good.
const AWAY_MAX: Duration = Duration::from_secs(30);

/// No island answered, or the pipe answered in its place: it quits (`the island is quitting`) or
/// is busy (`the island did not answer within 5s`). The island's own refusals begin otherwise.
fn away_now(failure: &Failure) -> bool {
    match failure {
        Failure::NotRunning | Failure::Broken(_) => true,
        Failure::Refused(why, _) => why.starts_with("the island "),
    }
}

/// The exit code is 0 with the label printed, and 1 with nothing printed when nobody answered.
pub fn run(args: &[String]) -> Result<i32, String> {
    let options = Options::parse(args, &["button=", "id=", "timeout=", "icon=", "color=", "priority="])?;
    let what = match options.words[..] {
        // (no body is an empty one: under an id that is still up, the body of the question before would stay)
        [title] => json!({ "title": title, "subtitle": "" }),
        _ => {
            let [title, body] = options.exactly(["title", "body"])?;
            json!({ "title": title, "subtitle": body })
        }
    };
    // A label is what the script gets back, so the script names every button: there is no default.
    let buttons = options.values("button");
    match buttons.len() {
        0 => return Err("missing option: --button".into()),
        1..=3 => {}
        _ => return Err("more than three --button options".into()),
    }
    // (the island's own limit, checked here so that the label that breaks it can be named)
    if let Some(label) = buttons.iter().find(|label| !(1..=20).contains(&label.trim().chars().count())) {
        return Err(format!("bad value for --button: {label} (1 to 20 characters)"));
    }
    let timeout = options.values("timeout").last().copied().map(duration).transpose()?;
    let mut start = Map::from_iter([
        ("id".to_string(), Value::from(format!("ask-{}", std::process::id()))),
        ("buttons".to_string(), buttons.into()),
    ]);
    start.extend(fields(&options)?);
    // (these two are this command's own, and not for the island)
    start.retain(|name, _| name != "button" && name != "timeout");
    let id = start["id"].clone();

    // From here on Ctrl+C takes the question down instead of leaving it on the island.
    catch_interrupts();
    if let Err(failure) = send("activities", "start", with(start, what)) {
        return Ok(failure.report());
    }
    let asked = Instant::now();
    // Since when the island has not answered, if it does not.
    let mut away: Option<Instant> = None;
    loop {
        let late = timeout.is_some_and(|seconds| asked.elapsed() >= Duration::from_secs(seconds));
        let over = late || interrupted();
        if over {
            let mut end = json!({ "id": id, "result": "cancel" });
            if late {
                end["message"] = "No answer".into();
            }
            // Refused if the question went a moment ago. That may have been a click, so one more look follows.
            if send("activities", "end", end).is_ok() {
                return Ok(1);
            }
        }
        match send("activities", "answer", json!({ "id": id })) {
            Ok(answer) => {
                away = None;
                if let Some(label) = answer["answer"].as_str() {
                    print(label);
                    return Ok(0);
                }
            }
            // Dismissed, cleared or ended: nobody is going to answer.
            Err(Failure::Refused(why, _)) if why.starts_with("no such activity") => return Ok(1),
            // The island has gone, goes this moment or is busy. One that starts in its place, as after
            // an update, shows what ran before, this question too, and is asked for the answer like the first.
            Err(failure) if !over && away_now(&failure) && away.get_or_insert_with(Instant::now).elapsed() < AWAY_MAX => {}
            Err(failure) => {
                // (it may still be up: an island older than this command shows it and knows no `answer`)
                let _ = send("activities", "end", json!({ "id": id, "result": "cancel" }));
                return Ok(failure.report());
            }
        }
        if over {
            return Ok(1);
        }
        thread::sleep(POLL);
    }
}
