//! Scripted runs on a real desktop. Env `ISLE_TEST_SCRIPT` is a `;`-separated list of steps
//! that the island's loop runs in order; env `ISLE_TEST_LOG` names the file that records
//! what happened (the island has no console).
//!
//!   wait:<secs>   move:<x>,<y>   click:<x>,<y>   rclick:<x>,<y>   wheel:<x>,<y>,<dy>
//!   key:<name>    shot:<png path>   display:   log:<text>   quit
//!   display:<w>,<h>,<scale>        pretends the monitor is that size and scale, with no taskbar,
//!                                  until the island's own check (every 2 s) finds out the truth
//!   hit:<x>,<y>                    which window Windows finds at that point
//!   post:<msg>,<wparam>,<lparam>   posts a raw message to the island window (0x.. is hex),
//!                                  or sends it if Windows will not post that message
//!   lower:                         puts the island behind the taskbar, as a click on the taskbar does
//!   away:                          makes the window that was in front when the island started the
//!                                  foreground window again, as a click on that window does
//!   forget:                        the window to give focus back to is "gone"
//!   noflush:                       from here on DwmFlush "returns at once", as when the display sleeps
//!   slow:<ms>                      from here on rendering a frame takes at least that long
//!   ipc:<target>.<cmd>             a request as the pipe would deliver it, for example ipc:shell.quit
//!   ipc-in-render:<target>.<cmd>   the same, but the app gets it while a frame is being drawn: this
//!                                  stands for drawing code that queues a command
//!   presence:<fullscreen|normal>   what the presence provider would report
//!   shadow:<on|off>                gives every frame a shadow: a translucent blue box the size of the
//!                                  frame (the stub app draws none; blue, so that it shows on black glass
//!                                  if it ever ends up in front of it)
//!   capture:<exclude|normal>       keeps the island out of screen captures, as the host does on request
//!
//! Positions are pixels relative to the monitor. Pointer and key steps go straight to the
//! app: the real mouse and keyboard are never touched.

use isle_core::geom::{vec2, RectI, Vec2};
use isle_core::ipc::Request;
use isle_core::sys::{
    Button, DisplayInfo, IpcCall, Key, KeyEvent, Modifiers, PointerEvent, PointerKind, PresenceState, SysEvent,
};
use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;
use windows::Win32::System::Diagnostics::Debug::IsDebuggerPresent;

#[derive(Debug)]
pub enum Step {
    Wait(f64),
    Input(Vec<SysEvent>),
    Shot(PathBuf),
    /// None: ask Windows again and send what it says.
    Display(Option<DisplayInfo>),
    /// Its text goes into the log with every other step's.
    Log,
    Hit(Vec2),
    Post(u32, usize, isize),
    Lower,
    Away,
    Forget,
    NoFlush,
    Slow(Duration),
    InRender(SysEvent),
    Shadow(bool),
    Capture(bool),
    Quit,
}

#[derive(Default)]
pub struct Harness {
    steps: VecDeque<String>,
    /// When the next step may run; `wait:` moves it.
    due: f64,
    log: Option<File>,
    pub loops: u64,
    pub presents: u64,
    /// Set by `noflush:`.
    pub no_flush: bool,
    /// Set by `slow:`.
    pub slow: Duration,
    /// From `ipc-in-render:`, until the next frame is drawn.
    pub in_render: Option<SysEvent>,
    /// Set by `shadow:`.
    pub fake_shadow: bool,
    halo: Vec<u8>,
    burst: Option<Burst>,
}

/// One uninterrupted stretch of animation.
#[derive(Default)]
struct Burst {
    first: f64,
    last: f64,
    presents: u32,
    longest_gap: f64,
    quick_flushes: u32,
    guard_sleeps: u32,
    /// Total and worst time spent rendering a frame, then the same for presenting one.
    render: (Duration, Duration),
    present: (Duration, Duration),
}

impl Harness {
    /// Only for a test island. The one exception is `under_debugger` below: it tests the way of the
    /// keyboard focus, which a profile island never takes, and is told by its being a debugger.
    pub fn from_env(profile: bool) -> Harness {
        if !profile && !unsafe { IsDebuggerPresent() }.as_bool() {
            return Harness::default();
        }
        let script = std::env::var("ISLE_TEST_SCRIPT").unwrap_or_default();
        let steps = script.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
        let log = std::env::var_os("ISLE_TEST_LOG").and_then(|path| File::create(path).ok());
        Harness { steps, log, ..Default::default() }
    }

    pub fn logging(&self) -> bool {
        self.log.is_some()
    }

    pub fn log(&mut self, now: f64, text: &str) {
        if let Some(file) = &mut self.log {
            let _ = writeln!(file, "[{now:8.3}] {text}");
        }
    }

    /// The next step to run now, if one is due, with its text. Waits are served here.
    pub fn next(&mut self, now: f64) -> Option<(String, Step)> {
        while now >= self.due {
            let text = self.steps.pop_front()?;
            match parse(&text) {
                Some(Step::Wait(secs)) => self.due = now + secs,
                Some(step) => return Some((text, step)),
                None => self.log(now, &format!("bad step {text:?}")),
            }
        }
        None
    }

    /// When the loop has to be awake for the script.
    pub fn due(&self) -> Option<f64> {
        (!self.steps.is_empty()).then_some(self.due)
    }

    /// For `shadow:on`: the stand-in shadow for a frame of this size, a premultiplied blue at 38 %.
    pub fn halo(&mut self, width: u32, height: u32) -> Option<&[u8]> {
        if !self.fake_shadow {
            return None;
        }
        self.halo.clear();
        self.halo.resize(width as usize * height as usize * 4, 0);
        self.halo.chunks_exact_mut(4).for_each(|pixel| pixel.copy_from_slice(&[0, 60, 96, 96]));
        Some(&self.halo)
    }

    /// Called once per turn of the loop. Counts, and reports on every stretch of animation: its
    /// frame rate, what a frame cost to render and to present (`cost`), how often the wait for
    /// the compositor came back in under a millisecond (`quick`), and how often the loop slept
    /// because it took that for spinning (`guard_slept`).
    pub fn frame(
        &mut self,
        now: f64,
        animating: bool,
        presented: bool,
        cost: (Duration, Duration),
        quick: bool,
        guard_slept: bool,
    ) {
        if self.log.is_none() {
            return;
        }
        self.loops += 1;
        self.presents += presented as u64;
        if self.burst.is_none() && animating && presented {
            self.burst = Some(Burst { first: now, last: now, ..Default::default() });
        }
        let Some(burst) = &mut self.burst else { return };
        if presented {
            burst.presents += 1;
            burst.longest_gap = burst.longest_gap.max(now - burst.last);
            burst.last = now;
            burst.render = (burst.render.0 + cost.0, burst.render.1.max(cost.0));
            burst.present = (burst.present.0 + cost.1, burst.present.1.max(cost.1));
        }
        burst.quick_flushes += quick as u32;
        burst.guard_sleeps += guard_slept as u32;
        if !animating {
            let span = burst.last - burst.first;
            let ms = |(total, worst): (Duration, Duration)| {
                format!(
                    "{:.2}/{:.2} ms",
                    total.as_secs_f64() * 1000.0 / burst.presents.max(1) as f64,
                    worst.as_secs_f64() * 1000.0
                )
            };
            let line = format!(
                "animation: {} presents in {span:.3} s = {:.1} fps, longest gap {:.1} ms, {} quick flushes, \
                 {} guard sleeps, average/worst render {}, present {}",
                burst.presents,
                burst.presents.saturating_sub(1) as f64 / span.max(1e-9),
                burst.longest_gap * 1000.0,
                burst.quick_flushes,
                burst.guard_sleeps,
                ms(burst.render),
                ms(burst.present)
            );
            self.burst = None;
            self.log(now, &line);
        }
    }
}

fn parse(text: &str) -> Option<Step> {
    let (name, arg) = text.split_once(':').unwrap_or((text, ""));
    let numbers: Vec<f32> = arg.split(',').map(|s| s.trim().parse()).collect::<Result<_, _>>().unwrap_or_default();
    let at = || Some(vec2(*numbers.first()?, *numbers.get(1)?));
    let pointer = |kinds: &[PointerKind]| {
        let pos = at()?;
        let event = |&kind| SysEvent::Pointer(PointerEvent { kind, pos, mods: Modifiers::default() });
        Some(Step::Input(kinds.iter().map(event).collect()))
    };
    match name {
        "wait" => Some(Step::Wait(arg.trim().parse().ok()?)),
        "move" => pointer(&[PointerKind::Move]),
        "click" => pointer(&[PointerKind::Down(Button::Left), PointerKind::Up(Button::Left)]),
        "rclick" => pointer(&[PointerKind::Down(Button::Right), PointerKind::Up(Button::Right)]),
        "wheel" => pointer(&[PointerKind::Wheel { dx: 0.0, dy: *numbers.get(2)? }]),
        "key" => {
            let key = key(arg.trim())?;
            let event = |down| SysEvent::Key(KeyEvent { key, down, repeat: false, mods: Modifiers::default() });
            // A character has no release, as with WM_CHAR.
            Some(Step::Input(if matches!(key, Key::Char(_)) {
                vec![event(true)]
            } else {
                vec![event(true), event(false)]
            }))
        }
        "shot" => Some(Step::Shot(arg.into())),
        "display" => Some(Step::Display(match numbers[..] {
            [w, h, scale] => {
                let monitor = RectI { x: 0, y: 0, w: w as i32, h: h as i32 };
                Some(DisplayInfo { scale, monitor, work: monitor, taskbar: None, refresh_hz: 60.0 })
            }
            _ => None,
        })),
        "log" => Some(Step::Log),
        "hit" => at().map(Step::Hit),
        "post" => {
            let number = |s: &str| match s.trim().strip_prefix("0x") {
                Some(hex) => i64::from_str_radix(hex, 16),
                None => s.trim().parse(),
            };
            let v: Vec<i64> = arg.split(',').map(number).collect::<Result<_, _>>().ok()?;
            Some(Step::Post(*v.first()? as u32, *v.get(1)? as usize, *v.get(2)? as isize))
        }
        "lower" => Some(Step::Lower),
        "away" => Some(Step::Away),
        "forget" => Some(Step::Forget),
        "noflush" => Some(Step::NoFlush),
        "slow" => Some(Step::Slow(Duration::try_from_secs_f64(arg.trim().parse::<f64>().ok()? / 1000.0).ok()?)),
        "ipc" => Some(Step::Input(vec![ipc(arg)?])),
        "ipc-in-render" => ipc(arg).map(Step::InRender),
        "shadow" => switch(arg, "on", "off").map(Step::Shadow),
        "capture" => switch(arg, "exclude", "normal").map(Step::Capture),
        "presence" => {
            let state = PresenceState { fullscreen: arg.trim() == "fullscreen", ..Default::default() };
            Some(Step::Input(vec![SysEvent::Presence(state)]))
        }
        "quit" => Some(Step::Quit),
        _ => None,
    }
}

/// `target.cmd` as the request the pipe would deliver.
fn ipc(arg: &str) -> Option<SysEvent> {
    let (target, cmd) = arg.split_once('.')?;
    Some(SysEvent::Ipc(IpcCall { call: 0, request: Request::new(target, cmd, serde_json::Value::Null) }))
}

/// A step whose argument is one of two words.
fn switch(arg: &str, yes: &str, no: &str) -> Option<bool> {
    match arg.trim() {
        word if word == yes => Some(true),
        word if word == no => Some(false),
        _ => None,
    }
}

fn key(name: &str) -> Option<Key> {
    Some(match name {
        "Escape" => Key::Escape,
        "Enter" => Key::Enter,
        "Space" => Key::Space,
        "Tab" => Key::Tab,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Left" => Key::Left,
        "Right" => Key::Right,
        "Up" => Key::Up,
        "Down" => Key::Down,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        _ => match (name.strip_prefix('F').and_then(|n| n.parse().ok()), name.chars().count()) {
            (Some(n @ 1..=24), _) => Key::F(n),
            (_, 1) => Key::Char(name.chars().next()?),
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(script: &str) -> Vec<String> {
        script.split(';').map(|s| parse(s).map_or("bad".into(), |step| format!("{step:?}"))).collect()
    }

    #[test]
    fn parses_every_kind_of_step() {
        let s = steps(concat!(
            r"wait:1.5;click:1280,24;wheel:1,2,-1;key:Escape;key:F5;key:a;shot:C:\out\a.png;display:;log:a: b;",
            "hit:3,4;post:0x200,0,65537;lower:;quit;display:800,600,1.5;noflush:;ipc:shell.quit;away:;",
            "presence:fullscreen;forget:;slow:5.5;ipc-in-render:shell.ping;shadow:on;shadow:off;",
            "capture:exclude;capture:normal"
        ));
        assert_eq!(s[0], "Wait(1.5)");
        assert!(
            s[1].contains("Down(Left)") && s[1].contains("Up(Left)") && s[1].contains("x: 1280.0, y: 24.0"),
            "{}",
            s[1]
        );
        assert!(s[2].contains("Wheel { dx: 0.0, dy: -1.0 }"), "{}", s[2]);
        assert!(s[3].contains("key: Escape, down: true") && s[3].contains("key: Escape, down: false"), "{}", s[3]);
        assert!(s[4].contains("key: F(5)"), "{}", s[4]);
        assert!(s[5].contains("Char('a')") && !s[5].contains("down: false"), "{}", s[5]);
        assert_eq!(s[6], r#"Shot("C:\\out\\a.png")"#);
        assert_eq!(
            &s[7..13],
            ["Display(None)", "Log", "Hit(Vec2 { x: 3.0, y: 4.0 })", "Post(512, 0, 65537)", "Lower", "Quit"]
        );
        assert!(
            s[13].contains("scale: 1.5, monitor: RectI { x: 0, y: 0, w: 800, h: 600 }")
                && s[13].contains("taskbar: None"),
            "{}",
            s[13]
        );
        assert_eq!(s[14], "NoFlush");
        assert!(s[15].contains(r#"target: "shell", cmd: "quit""#), "{}", s[15]);
        assert_eq!(s[16], "Away");
        assert!(s[17].contains("Presence(PresenceState { fullscreen: true"), "{}", s[17]);
        assert_eq!(&s[18..20], ["Forget", "Slow(5.5ms)"]);
        assert!(s[20].starts_with("InRender(Ipc(") && s[20].contains(r#"cmd: "ping""#), "{}", s[20]);
        assert_eq!(&s[21..], ["Shadow(true)", "Shadow(false)", "Capture(true)", "Capture(false)"]);
    }

    #[test]
    fn rejects_what_it_cannot_read() {
        let bad = "click:12;click:a,b;wheel:1,2;key:Nope;wait:soon;fly:1,2;post:1,2;ipc:quit;\
                   shadow:maybe;capture:;slow:fast;slow:-1;ipc-in-render:quit";
        assert_eq!(steps(bad), ["bad"; 13]);
    }

    #[test]
    fn waits_hold_back_the_steps_after_them() {
        let mut h =
            Harness { steps: ["log:a", "wait:2", "log:b", "quit"].map(String::from).into(), ..Default::default() };
        assert!(matches!(h.next(0.0), Some((text, Step::Log)) if text == "log:a"));
        assert!(h.next(0.0).is_none() && h.due() == Some(2.0));
        assert!(h.next(1.9).is_none());
        assert!(matches!(h.next(2.0), Some((text, Step::Log)) if text == "log:b"));
        assert!(matches!(h.next(2.0), Some((text, Step::Quit)) if text == "quit"));
        assert!(h.next(9.0).is_none() && h.due().is_none());
    }

    /// Runs isle-app with this test as its debugger, until it exits. Windows lets a debugged
    /// process take the foreground; a scripted run otherwise never may, because no real input
    /// reaches it. So this is how the focus hand-over is tested for real:
    ///   set ISLE_TEST_SCRIPT=... && cargo test -p isle-win --lib under_debugger -- --ignored
    #[test]
    #[ignore = "opens the island on the desktop and takes keyboard focus"]
    fn under_debugger() {
        use std::os::windows::process::CommandExt;
        use windows::Win32::Foundation::{DBG_CONTINUE, DBG_EXCEPTION_NOT_HANDLED};
        use windows::Win32::System::Diagnostics::Debug::{
            ContinueDebugEvent, WaitForDebugEvent, DEBUG_EVENT, EXCEPTION_DEBUG_EVENT, EXIT_PROCESS_DEBUG_EVENT,
        };
        use windows::Win32::System::Threading::DEBUG_ONLY_THIS_PROCESS;

        let test_exe = std::env::current_exe().unwrap(); // target\debug\deps\isle_win-<hash>.exe
        let app = test_exe.parent().unwrap().parent().unwrap().join("isle-app.exe");
        let mut child = std::process::Command::new(app).creation_flags(DEBUG_ONLY_THIS_PROCESS.0).spawn().unwrap();
        let mut event = DEBUG_EVENT::default();
        let mut past_first_breakpoint = false;
        loop {
            // If this gives up, the test ends, and a debugger that ends takes the island with it.
            unsafe { WaitForDebugEvent(&mut event, 30_000) }.expect("the island should exit within 30 s");
            // The first exception is the loader's breakpoint; any other belongs to the island.
            let ours =
                event.dwDebugEventCode != EXCEPTION_DEBUG_EVENT || !std::mem::replace(&mut past_first_breakpoint, true);
            let status = if ours { DBG_CONTINUE } else { DBG_EXCEPTION_NOT_HANDLED };
            unsafe { ContinueDebugEvent(event.dwProcessId, event.dwThreadId, status) }.unwrap();
            if event.dwDebugEventCode == EXIT_PROCESS_DEBUG_EVENT {
                break;
            }
        }
        assert!(child.wait().unwrap().success());
    }

    /// Prints the window that this process finds at each `x,y` (screen pixels) in ISLE_PROBE_AT,
    /// a `;`-separated list. The `hit:` step asks from the island's own thread, where Windows
    /// consults the island's window procedure; this asks from outside, as Windows itself does
    /// when it decides which program a click belongs to. Run it while the island is up:
    ///   set ISLE_PROBE_AT=1280,24;1280,45 && cargo test -p isle-win --lib window_from_point -- --ignored --nocapture
    #[test]
    #[ignore = "a probe of the desktop, not a test"]
    fn window_from_point() {
        use crate::util::strings::from_wide;
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, WindowFromPoint};

        for at in std::env::var("ISLE_PROBE_AT").unwrap().split(';') {
            let (x, y) = at.split_once(',').unwrap();
            let found =
                unsafe { WindowFromPoint(POINT { x: x.trim().parse().unwrap(), y: y.trim().parse().unwrap() }) };
            let mut class = [0u16; 64];
            unsafe { GetClassNameW(found, &mut class) };
            println!("{at} -> {:?} {}", found.0, from_wide(&class));
        }
    }
}
