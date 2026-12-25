//! Scripted runs of live activities for `isle-sim activities <dir>`: one contact sheet each.
//! The requests are the ones the `isle` command sends.

use crate::geom::RectI;
use crate::sim::scenarios::HOSTILE;
use crate::sim::{reference, Scenario, Sim};
use crate::sys::{Edge, SysEvent, Taskbar};
use serde_json::{json, Value};

pub fn all() -> Vec<(&'static str, Scenario)> {
    vec![
        ("determinate", determinate),
        ("indeterminate", indeterminate),
        ("two", two),
        ("endings", endings),
        ("messages", messages),
        ("hostile", hostile),
        ("view", view),
        ("view-many", view_many),
        ("questions", questions),
        ("scale", scale),
        ("reduce-motion", reduce_motion),
    ]
}

/// One request. A scenario that is refused is a broken scenario.
fn post(sim: &mut Sim, cmd: &str, args: Value) {
    let answer = sim.ipc("activities", cmd, args);
    assert!(answer.ok, "{cmd}: {answer:?}");
}

/// A script that posts its own progress, from start to "done".
fn determinate(sim: &mut Sim) {
    sim.columns = 5;
    sim.run(0.5);
    sim.snap("before");
    post(sim, "start", json!({ "id": "backup", "title": "Backing up photos", "progress": 0.0, "icon": "folder" }));
    sim.sequence("it takes the pill, at 0%", 0.5, 4);
    for percent in [7, 25, 42, 87, 100] {
        post(sim, "update", json!({ "id": "backup", "progress": percent as f64 / 100.0 }));
        sim.run(1.0);
        sim.snap(&format!("{percent}%: the edge is that far lit"));
    }
    post(sim, "end", json!({ "id": "backup", "message": "1,204 photos saved" }));
    sim.sequence("it ends well", 0.5, 5);
    sim.run(3.2);
    sim.sequence("four seconds on", 0.6, 5);
}

/// `isle run -- cargo build --release`: no telling how far, then a failure.
fn indeterminate(sim: &mut Sim) {
    sim.columns = 5;
    post(sim, "start", json!({ "id": "run-4242", "title": "cargo build --release", "indeterminate": true }));
    sim.run(0.8);
    sim.sequence("a segment travels the edge", 2.0, 5);
    for (wait, label) in [(57.0, "a minute on"), (600.0, "ten minutes: a digit wider"), (3000.0, "an hour")] {
        sim.advance(wait);
        sim.run(0.5);
        sim.snap(label);
    }
    post(sim, "update", json!({ "id": "run-4242", "progress": 0.3 }));
    sim.sequence("a percentage turns up", 0.5, 2);
    post(sim, "update", json!({ "id": "run-4242", "indeterminate": true }));
    sim.run(1.0);
    post(sim, "end", json!({ "id": "run-4242", "result": "fail", "message": "Exit code 101" }));
    sim.sequence("it fails", 0.5, 5);
    sim.run(3.2);
    sim.sequence("four seconds on", 0.6, 5);
}

/// Several at once: the highest priority has the pill, the next is the bubble.
fn two(sim: &mut Sim) {
    sim.columns = 4;
    post(sim, "start", json!({ "id": "build", "title": "Building", "indeterminate": true, "icon": "hammer" }));
    sim.run(1.0);
    sim.snap("one activity");
    post(sim, "start", json!({ "id": "backup", "title": "Backing up", "progress": 0.35, "icon": "folder", "color": "mint", "priority": 60 }));
    sim.sequence("a second, more important", 0.6, 3);
    sim.sequence("the bubble's edge travels too", 1.2, 4);
    post(sim, "start", json!({ "id": "render", "title": "Rendering", "progress": 0.8, "icon": "image", "color": "violet", "priority": 55 }));
    sim.run(1.0);
    sim.snap("a third, in between: it is the bubble now");
    post(sim, "end", json!({ "id": "backup" }));
    sim.sequence("the first one ends", 0.5, 3);
    sim.run(4.2);
    sim.snap("then the next two");
    let state = sim.state();
    let at = |side: &str| state["bubble_glass"][side].as_f64().unwrap_or(0.0) as f32;
    sim.click(at("x") + 17.0, at("y") + 17.0);
    sim.sequence("a click on the bubble swaps them", 0.9, 3);
}

/// How an activity can end. Success and failure have to be told apart without reading.
fn endings(sim: &mut Sim) {
    sim.columns = 4;
    let cases = [
        ("done, no message", 72.0, json!({})),
        ("done, with a message", 30.0, json!({ "message": "1,204 photos saved" })),
        ("failed: isle run", 5.0, json!({ "result": "fail", "message": "Exit code 101" })),
        ("failed, no message", 3725.0, json!({ "result": "fail" })),
        ("cancelled", 12.0, json!({ "result": "cancel" })),
        ("done in under a second", 0.0, json!({})),
        ("failed, with a message of two lines", 9.0, json!({ "result": "fail", "message": "The drive D: is full. 312 of 1,204 photos were copied before it stopped." })),
        ("done, with a title that is too long", 9.0, json!({ "title": "robocopy C:\\Users\\me\\Pictures\\2026 D:\\Backup\\Pictures\\2026 /e /z /r:3" })),
    ];
    for (label, secs, end) in cases {
        let title = end["title"].as_str().unwrap_or("Backing up photos");
        post(sim, "start", json!({ "id": "a", "title": title, "progress": 0.6 }));
        sim.run(0.6);
        sim.advance(secs);
        let mut end = end.clone();
        end["id"] = "a".into();
        post(sim, "end", end);
        sim.run(1.0);
        sim.snap(label);
        sim.run(3.6);
    }
    // the moment itself, frame by frame
    for (label, result) in [("the edge closes", "ok"), ("the edge turns", "fail")] {
        post(sim, "start", json!({ "id": "a", "title": "Backing up photos", "progress": 0.6 }));
        sim.run(1.0);
        post(sim, "end", json!({ "id": "a", "result": result }));
        sim.sequence(label, 0.4, 4);
        sim.run(4.0);
    }
}

/// `isle notify`: a message, such as a coding agent calling its person back.
fn messages(sim: &mut Sim) {
    sim.columns = 4;
    let cases = [
        ("a coding agent calls back", json!({ "title": "Agent", "body": "Waiting for your answer", "color": "amber" })),
        ("with a color", json!({ "title": "Backup finished", "body": "1,204 photos saved", "color": "mint" })),
        ("a title alone", json!({ "title": "Tea is ready" })),
        ("with an icon", json!({ "title": "Break", "body": "Stand up for five minutes", "icon": "coffee" })),
        ("a body of two lines", json!({ "title": "Agent", "body": "I have changed 14 files and all 212 tests pass. Shall I open the pull request now?", "color": "amber" })),
    ];
    for (label, note) in cases {
        post(sim, "notify", note);
        sim.run(1.0);
        sim.snap(label);
        sim.run(3.6);
    }
    post(sim, "notify", json!({ "title": "Agent", "body": "Waiting for your answer", "color": "amber", "seconds": 60 }));
    sim.sequence("one that stays", 0.5, 2);
    sim.click_pill();
    sim.sequence("until it is clicked", 0.5, 2);
    // over an activity: the message has the pill for its time, then hands it back
    post(sim, "start", json!({ "id": "build", "title": "Building", "indeterminate": true, "icon": "hammer" }));
    sim.run(1.0);
    post(sim, "notify", json!({ "title": "Tea is ready" }));
    sim.sequence("over an activity", 0.5, 2);
    sim.run(3.2);
    sim.sequence("and back", 0.6, 2);
}

/// Titles and messages that nobody chose to be nice to a layout.
fn hostile(sim: &mut Sim) {
    sim.columns = 4;
    // (all but the empty one: a title that shows nothing is refused)
    for (name, text) in HOSTILE.into_iter().filter(|(_, text)| !text.is_empty()) {
        post(sim, "start", json!({ "id": "a", "title": text, "progress": 0.5, "icon": "music" }));
        sim.run(1.0);
        sim.snap(&format!("{name}, with a percentage"));
        post(sim, "update", json!({ "id": "a", "indeterminate": true }));
        sim.run(4.0);
        sim.snap(&format!("{name}, 4 s on, with the time"));
        post(sim, "end", json!({ "id": "a", "message": text }));
        sim.run(1.0);
        sim.snap(&format!("{name}, as title and message of an ending"));
        sim.run(3.2);
        post(sim, "notify", json!({ "title": text, "body": text, "seconds": 1.5 }));
        sim.run(1.0);
        sim.snap(&format!("{name}, as a message"));
        post(sim, "clear", Value::Null);
        sim.run(0.6);
    }
}

/// Where things are in the open view, on the monitor: its corner, and its width.
fn glass(sim: &mut Sim) -> (f32, f32, f32) {
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
    (of("x"), of("y"), of("w"))
}

/// The open view: one block per activity.
fn view(sim: &mut Sim) {
    sim.columns = 4;
    post(sim, "start", json!({ "id": "wait", "title": "Waiting for review" }));
    sim.run(0.2);
    post(sim, "start", json!({ "id": "run-4242", "title": "cargo build --release", "indeterminate": true, "icon": "hammer" }));
    sim.run(0.2);
    let backup = json!({ "id": "backup", "title": "Backing up photos", "subtitle": "D:\\Photos\\2026\\December", "progress": 0.42, "eta": 95, "icon": "folder", "color": "mint" });
    post(sim, "start", backup);
    sim.run(0.6);
    sim.click_pill();
    sim.sequence("a click on the pill opens the view", 0.6, 3);
    sim.advance(27.0);
    sim.run(0.5);
    sim.snap("half a minute on: the times have moved");
    // the dismiss button of the first block
    let (x, y, w) = glass(sim);
    sim.move_to(x + w - 25.0, y + 34.0);
    sim.run(0.4);
    sim.snap("pointer over a dismiss button");
    sim.click(x + w - 25.0, y + 34.0);
    sim.run(0.8);
    sim.snap("dismissed: two are left");
    post(sim, "end", json!({ "id": "run-4242", "result": "fail", "message": "Exit code 101" }));
    sim.run(0.5);
    sim.snap("one fails while the view is open");
    post(sim, "update", json!({ "id": "wait", "progress": 1.0 }));
    post(sim, "end", json!({ "id": "wait" }));
    sim.run(0.5);
    sim.snap("and the other is done");
    sim.run(3.2);
    sim.snap("four seconds after it failed, that one goes");
    sim.run(4.0);
    sim.snap("the other has its four seconds, and the view goes with it");
    sim.run(0.8);
    sim.snap("nothing is left");
}

/// More than fit: the view scrolls. And every hostile title at once.
fn view_many(sim: &mut Sim) {
    sim.columns = 3;
    for (i, (_, text)) in HOSTILE.iter().filter(|(_, text)| !text.is_empty()).enumerate() {
        let progress = if i % 3 == 2 { Value::Null } else { json!((i as f64 + 1.0) / 8.0) };
        let args = json!({ "id": format!("a{i}"), "title": text, "subtitle": text, "progress": progress, "indeterminate": i % 3 == 2, "eta": 40 * i });
        post(sim, "start", args);
        sim.run(0.1);
    }
    for i in 0..3 {
        post(sim, "start", json!({ "id": format!("b{i}"), "title": format!("Job {}", i + 1), "progress": 0.3 * i as f64 }));
        sim.run(0.1);
    }
    sim.run(0.5);
    sim.click_pill();
    sim.run(1.0);
    sim.snap("nine activities, the newest first");
    let (x, y, w) = glass(sim);
    sim.wheel(x + w / 2.0, y + 200.0, -4.0);
    sim.run(0.8);
    sim.snap("four notches down");
    sim.wheel(x + w / 2.0, y + 200.0, -40.0);
    sim.run(0.8);
    sim.snap("the end of the list");
}

/// `isle ask`: an activity with buttons, such as a coding agent that wants a yes or a no.
fn questions(sim: &mut Sim) {
    sim.columns = 4;
    let agent = json!({ "id": "ask-4242", "title": "Agent", "subtitle": "Delete 14 files in the build folder?", "color": "amber", "buttons": ["Allow", "Deny"] });
    post(sim, "start", agent.clone());
    sim.sequence("a question opens the view by itself", 0.3, 3);
    // the first of its two buttons
    let (x, y, _) = glass(sim);
    let (bx, by) = (x + 120.0, y + 110.0);
    sim.move_to(bx, by);
    sim.run(0.4);
    sim.snap("pointer over a button");
    sim.press(bx, by);
    sim.run(0.3);
    sim.snap("pressed");
    sim.release(bx, by);
    sim.sequence("clicked: it goes, and no banner says so", 0.3, 3);
    sim.leave();
    let cases = [
        ("one button", json!(["Done"])),
        ("three", json!(["Save", "Don't save", "Cancel"])),
        ("the longest labels there are: one", json!(["Allow in this folder"])),
        ("two of them", json!(["Allow in this folder", "Deny and stop asking"])),
        ("three: they are cut", json!(["Allow in this folder", "Always allow it here", "Deny and stop asking"])),
        ("labels nobody chose to be nice", json!(["東京事変 群青日和", "🎧 Now playing 🎶🔥", "مرحبا بالعالم"])),
    ];
    for (label, buttons) in cases {
        post(sim, "clear", Value::Null);
        sim.run(0.6);
        let mut question = agent.clone();
        question["buttons"] = buttons;
        post(sim, "start", question);
        sim.run(0.8);
        sim.snap(label);
    }
    post(sim, "clear", Value::Null);
    sim.run(0.6);
    // beside what runs: the newer is on top
    let backup = json!({ "id": "backup", "title": "Backing up photos", "subtitle": "D:\\Photos\\2026\\December", "progress": 0.42, "eta": 95, "icon": "folder", "color": "mint" });
    post(sim, "start", backup);
    sim.run(1.0);
    post(sim, "start", agent.clone());
    sim.run(0.8);
    sim.snap("a question beside a running activity");
    post(sim, "update", json!({ "id": "ask-4242", "priority": 10 }));
    sim.run(0.8);
    sim.snap("and under it, with a lower priority");
    post(sim, "update", json!({ "id": "ask-4242", "progress": 0.5, "eta": 30 }));
    sim.run(0.8);
    sim.snap("a question that also shows progress");
    post(sim, "update", json!({ "id": "ask-4242", "buttons": [] }));
    sim.run(0.8);
    sim.snap("an update takes the buttons away");
    post(sim, "clear", Value::Null);
    sim.run(0.6);
    // nobody comes: the view closes, the question waits in the pill
    post(sim, "start", agent);
    sim.run(7.9);
    sim.sequence("8 s and the pointer never came: the view closes, the question waits in the pill", 0.9, 3);
    sim.click_pill();
    sim.run(0.8);
    sim.snap("a click on the pill opens it again");
}

/// The same things on a 4K monitor at 150%: nothing is laid out in pixels of the screen.
fn scale(sim: &mut Sim) {
    sim.columns = 3;
    let mut display = reference();
    for r in [&mut display.monitor, &mut display.work] {
        (r.w, r.h) = (3840, 2160);
    }
    display.work = RectI { y: 72, h: 2160 - 72, ..display.work };
    display.taskbar = Some(Taskbar { edge: Edge::Top, rect: RectI { x: 0, y: 0, w: 3840, h: 72 }, centered: false, auto_hide: false });
    display.scale = 1.5;
    sim.send(SysEvent::Display(display));
    post(sim, "start", json!({ "id": "build", "title": "Building", "indeterminate": true, "icon": "hammer" }));
    sim.run(0.3);
    post(sim, "start", json!({ "id": "backup", "title": "Backing up photos", "subtitle": "D:\\Photos\\2026", "progress": 0.62, "eta": 95, "icon": "folder", "priority": 60 }));
    sim.run(1.5);
    sim.snap("150%: the pill, its edge, the bubble");
    sim.click_pill();
    sim.run(1.0);
    sim.snap("150%: the view");
    sim.key(crate::sys::Key::Escape);
    sim.leave();
    sim.run(0.8);
    post(sim, "end", json!({ "id": "backup", "message": "1,204 photos saved" }));
    sim.run(1.0);
    sim.snap("150%: done");
    sim.run(3.5);
    post(sim, "end", json!({ "id": "build", "result": "fail", "message": "Exit code 101" }));
    sim.run(1.0);
    sim.snap("150%: failed");
}

/// With "reduce motion" on, what would travel without end is lit and stays where it is:
/// the segment on the pill's edge (the island's), round the bubble and in the bar of the view.
fn reduce_motion(sim: &mut Sim) {
    sim.columns = 3;
    let set = sim.ipc("shell", "config.set", json!({ "path": "appearance.reduce_motion", "value": true }));
    assert!(set.ok, "{set:?}");
    post(sim, "start", json!({ "id": "build", "title": "Building", "indeterminate": true, "icon": "hammer" }));
    sim.run(1.2);
    sim.snap("reduce motion, no telling how far: lit over the top of the pill");
    post(sim, "start", json!({ "id": "backup", "title": "Backing up", "progress": 0.35, "icon": "folder", "color": "mint", "priority": 60 }));
    sim.sequence("in the bubble: lit over the top, and it stays", 1.0, 2);
    sim.click_pill();
    sim.sequence("in the view: lit in the middle of its bar, and it stays", 1.0, 2);
}
