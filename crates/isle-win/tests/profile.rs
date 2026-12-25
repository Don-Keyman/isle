//! Two real islands side by side, each with a profile of its own. They run without a window,
//! and `APPDATA` and `LOCALAPPDATA` point to an empty folder, so that anything they would
//! write among the user's files shows up there.
#![cfg(windows)]

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

struct Island {
    process: Child,
    profile: PathBuf,
}

impl Drop for Island {
    fn drop(&mut self) {
        let _ = self.process.kill(); // whatever the test came to, no island stays behind
        let _ = self.process.wait();
    }
}

fn program(exe: &str, profile: &Path, args: &[&str]) -> Command {
    let user = profile.with_file_name("user");
    let mut command = Command::new(exe);
    command.args(args).env("ISLE_PROFILE", profile).env("APPDATA", &user).env("LOCALAPPDATA", &user);
    command.env_remove("ISLE_PIPE").creation_flags(CREATE_NO_WINDOW.0).stdin(Stdio::null());
    command
}

/// Exit code and standard output of the client.
fn isle(profile: &Path, args: &[&str]) -> (i32, String) {
    let output = program(env!("CARGO_BIN_EXE_isle"), profile, args).output().unwrap();
    (output.status.code().unwrap(), String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}: not within 10 s");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Everything in this directory and the ones below it: files, and directories even when empty.
fn everything(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
        if path.is_dir() {
            found.extend(everything(&path));
        }
        found.push(path);
    }
    found
}

/// What Windows itself writes where LOCALAPPDATA points, and the directories on the way there.
/// Traced: it is there once `DeviceInformation::CreateWatcherAqsFilter` (devices provider) returns.
fn windows_cache(path: &Path, user: &Path) -> bool {
    let caches = user.join(r"Microsoft\Windows\Caches");
    if path.is_dir() {
        return path != user && caches.starts_with(path);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // Such as cversions.3.db and {<a GUID>}.3.ver0x0000000000000002.db
    let named = name.starts_with("cversions.") || name.starts_with('{') && name.contains("}.");
    path.parent() == Some(&caches) && named && name.ends_with(".db")
}

impl Island {
    fn start(profile: PathBuf) -> Island {
        // (with an argument that is not Unicode, as a path can be: that is no reason not to start)
        let odd: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xD800]);
        let process = program(env!("CARGO_BIN_EXE_isle-app"), &profile, &["--headless"]).arg(odd).spawn().unwrap();
        let island = Island { process, profile };
        wait_for("the first ping", || isle(&island.profile, &["ping"]).0 == 0);
        island
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.profile.join("isle.log")).unwrap()
    }
}

#[test]
fn two_profiles_run_side_by_side_and_touch_nothing_of_the_users() {
    let root = std::env::var_os("ISLE_TEST_DIR").unwrap_or(env!("CARGO_TARGET_TMPDIR").into());
    let root = PathBuf::from(root).join("profiles");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("user")).unwrap();
    // A config that cannot be read is named in the log, which shows whose config was read.
    std::fs::create_dir(root.join("a")).unwrap();
    std::fs::write(root.join("a").join("config.json"), "not json").unwrap();

    let mut a = Island::start(root.join("a"));
    let mut b = Island::start(root.join("b")); // this directory does not exist yet
    for island in [&a, &b] {
        assert_eq!(isle(&island.profile, &["ping"]), (0, "ok".into()));
        // Answered is what counts; what the answer says is the core's business.
        let (code, answer) = isle(&island.profile, &["call", "shell", "state"]);
        assert!(code <= 1 && answer.starts_with("{\"ok\":"), "{code} {answer}");
        let log = island.log();
        assert!(log.contains(&format!("starting, pid {}\n", island.process.id())), "{log}");
        assert_eq!(log.matches("starting, pid").count(), 1, "{log}");
        assert_eq!(log.contains("config.json cannot be read"), island.profile == a.profile, "{log}");
        assert!(island.profile.join("data").is_dir());
    }

    // Starting a profile that already runs reaches that island and leaves.
    let mut again = program(env!("CARGO_BIN_EXE_isle-app"), &b.profile, &["--headless"]).spawn().unwrap();
    wait_for("the second start of b", || again.try_wait().unwrap().is_some());
    assert!(again.wait().unwrap().success());

    assert_eq!(isle(&a.profile, &["quit"]).0, 0);
    wait_for("a quitting", || a.process.try_wait().unwrap().is_some());
    assert_eq!(isle(&a.profile, &["ping"]).0, 3, "a is gone");
    assert_eq!(isle(&b.profile, &["ping"]).0, 0, "b is not");
    assert_eq!(isle(&b.profile, &["quit"]).0, 0);
    wait_for("b quitting", || b.process.try_wait().unwrap().is_some());

    let user = root.join("user");
    let mut left = everything(&user);
    left.retain(|path| !windows_cache(path, &user));
    assert!(left.is_empty(), "written among the user's files: {left:?}");
}

#[test]
fn what_a_script_posted_is_back_when_the_island_starts_again() {
    let root = std::env::var_os("ISLE_TEST_DIR").unwrap_or(env!("CARGO_TARGET_TMPDIR").into());
    let root = PathBuf::from(root).join("again");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("user")).unwrap();
    let profile = root.join("p");

    let mut first = Island::start(profile.clone());
    let posted = r#"{"id":"backup","title":"Backing up","progress":0.4}"#;
    assert_eq!(isle(&profile, &["call", "activities", "start", posted]).0, 0);
    assert!(profile.join("data").join("activities.json").exists(), "kept for the island that starts next");
    assert_eq!(isle(&profile, &["quit"]).0, 0);
    wait_for("the first quitting", || first.process.try_wait().unwrap().is_some());

    let mut second = Island::start(profile.clone());
    let (code, list) = isle(&profile, &["call", "activities", "list"]);
    assert!(code == 0 && list.contains(r#""id":"backup""#) && list.contains(r#""progress":0.4"#), "{code} {list}");
    // and the script goes on as if nothing had been
    assert_eq!(isle(&profile, &["call", "activities", "end", r#"{"id":"backup"}"#]).0, 0);
    assert_eq!(isle(&profile, &["quit"]).0, 0);
    wait_for("the second quitting", || second.process.try_wait().unwrap().is_some());
}
