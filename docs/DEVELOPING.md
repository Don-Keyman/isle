# Developing Isle

```
crates/isle-core/   pure Rust, builds and tests on Linux too. sys/ and app.rs's public API are the contract.
crates/isle-win/    Windows only (empty elsewhere). shell/ = window and loop, host/ = everything around it,
                    providers/ = one OS watcher per Capability, util/ = shared helpers.
```

## Setting up on Windows

You need Windows 11, git and [rustup](https://rustup.rs). Visual Studio is not needed. In PowerShell:

```
rustup toolchain install 1.97.0-x86_64-pc-windows-gnu --profile minimal --component llvm-tools
git clone https://github.com/Don-Keyman/isle
cd isle
rustup override set 1.97.0-x86_64-pc-windows-gnu
mkdir out\shim
copy "$(rustc --print sysroot)\lib\rustlib\x86_64-pc-windows-gnu\bin\llvm-ar.exe" out\shim\dlltool.exe
```

The last two lines make the `dlltool` that rustc needs for the imports of the `windows` crates: LLVM's `llvm-ar`
acts as one under that name. (The one that ships with the toolchain cannot run without `as.exe`.) `out` is ignored
by git. The linker is the toolchain's own `rust-lld`; `.cargo/config.toml` sets it and says why.

In every new PowerShell window, put the shim on the `PATH` before you build:

```
$env:PATH = "$PWD\out\shim;$env:PATH"
cargo build --release -p isle-win
```

`isle-app.exe` and `isle.exe` are then in `target\release`. For testing, `cargo build -p isle-win` is quicker and puts
them in `target\debug`.

## Tests

```
cargo test -p isle-core
cargo test -p isle-win
```

- The `isle-core` tests touch nothing outside the temp folder and run anywhere.
- The `isle-win` tests run on the real desktop. They show a tray icon for a moment, set and remove the real "Start with
  Windows" entry, and register test shortcuts. Run one copy of them at a time.
- Run them before a release: CI does not, apart from `resources`. Run them once on a screen scaled to 125% or more
  too. Those about windows that ignore the scale have nothing to check at 100%.
- Do not run `isle-win` with `--ignored` as a whole. Some of those tests talk to your devices, and
  `shell::harness::under_debugger` starts an island that takes the keyboard and carries out real commands. Run them
  by name.

On Linux, install Rust 1.97 (`rustup toolchain install 1.97.0`, then `rustup override set 1.97.0` in the checkout).
`cargo test -p isle-core` and the simulator work there as they are. `tools/wincheck.sh` checks the types of `isle-win`;
it needs `rustup component add rust-src` first, and cannot link or run it.

## Looking at it

The simulator plays scripted scenes and writes each as a picture:

```
cargo run -p isle-core --bin isle-sim -- list
cargo run -p isle-core --bin isle-sim -- media out
```

Its content is made up. Run it on Windows before you call a drawing finished: only there it has the real font.
`isle probe <provider> <seconds>` prints what a provider reports on the PC you test on. It is no island: a command
you give it is carried out for real.

The clips in the README are scenes too, in `crates/isle-core/src/sim/clips.rs`. `tools/clips.sh` makes them again, in
Git Bash and with `ffmpeg` on the `PATH`: `isle-sim film <clip> <out dir>` writes the frames of one, 30 to the second,
and ffmpeg turns those into `docs/img/<clip>.gif`.

## An island for testing

An island with a profile runs beside the one you use and leaves the PC alone, with one exception: it does keep
the PC awake when told to, until it ends. Set `ISLE_PROFILE` to a folder, for example in Command Prompt:

```
set "PATH=%CD%\out\shim;%PATH%"
cargo build -p isle-win
set "ISLE_PROFILE=%CD%\out\profile"
start "" target\debug\isle-app.exe
target\debug\isle.exe ping
target\debug\isle.exe quit
```

- It keeps its files in that folder (`config.json`, `data\`, `isle.log`), and `isle.exe` with the same variable talks
  to it and to no other. Without the variable `isle.exe` talks to your own island. `ISLE_PIPE`, if set, wins.
- It has no tray icon, registers no shortcuts, and does not carry out commands that would change the PC (volume, media,
  opening things, clipboard). Each leaves a line `profile: not executed: <command>` in `isle.log`, which is how you
  check that a button works. `crates/isle-win/src/host/profile.rs` has the list.
- It never takes the keyboard, so a click elsewhere does not close its view: use `isle toggle`.
- Quit it before you build again, since Windows does not overwrite a running program.
- It sits where every island sits. `placement` in its `config.json` has offsets. Leave the Peripherals module off in it
  unless that is what you test: several islands that ask one mouse at once get in each other's way.
- `isle debug ...` sends it input and takes pictures of the screen, and `ISLE_TEST_SCRIPT` gives it steps to run
  (`crates/isle-win/src/shell/harness.rs`). `isle call shell frame "{\"path\":\"C:\\isle\\frame.png\"}"` saves a
  picture of the island alone.

## Rules for tests

They run on somebody's PC, with music playing and a hand on the mouse.

- Reading is always fine. What a test changes it puts back at once, also when it fails.
- No synthetic mouse or keyboard input to Windows. `isle debug` hands its input to the island and to nothing else.
- Hardware is only read. Nothing is written to a device over HID, and nothing to a monitor except the value it has.
- No consent dialogs, no window left behind, no process left running, and none ended that the test did not start.

## Conventions in the Windows code

- A provider's `start` returns fast, runs on a thread of its own, reports the current state at once and then only
  changes. Dropping the provider stops the thread.
- No `unwrap` or `expect` on what Windows returns: log it and carry on. A provider that cannot work on a PC reports
  nothing.
- Nothing polls faster than once a second without a reason in the code. Prefer notifications.
- Never log what somebody copied, was notified of, or named a file ([SECURITY.md](../SECURITY.md)).

## Building on a second PC from Linux

The ordinary way is to build on the Windows PC itself. If your checkout is on Linux, `tools/pack.sh <name>` packs it
into `out/<name>.tar` (or into the folder `ISLE_PACK_OUT` names). On the PC make a folder with the three files of
`tools/remote/` in its `tools`, the toolchain and the shim in its `.toolchain` (`rustup`, `cargo`, `shim`), and the
tar in its `in`. Then `tools\w.cmd <name> build -p isle-win` unpacks it to `w\<name>\src` and runs cargo there. This
needs Python. `ISLE_ROOT` overrides the folder, which is otherwise the one above `tools`.

## Releases

A release is made on GitHub, never on a PC: programs built on a PC carry the names of its folders.

1. Set the version in `Cargo.toml` (`[workspace.package]`), build once so that `Cargo.lock` follows, and give the
   version its part in `CHANGELOG.md`. The plugin for Claude Code takes the same version, in
   `integrations/claude-code/.claude-plugin/plugin.json`: Claude Code offers an update when that number changes, and
   a test says when the two differ.
2. When that is on `main`, tag it: `git tag v<version>`, then `git push origin v<version>`.
3. When the release is out, name it in `bucket/isle.json`, which is what Scoop installs from: the version, where
   it stands in `version`, `url` and `extract_dir`, and under `hash` the checksum from the release's
   `SHA256SUMS.txt`. Scoop's own `checkver.ps1 -Update` writes the same. Until then Scoop goes on installing the
   release before.

`.github/workflows/release.yml` then tests and builds, checks that the tag is the version the programs carry, packs
them with `tools/pack-release.ps1` and publishes the zip with its checksum. The text of the release is that version's
part of `CHANGELOG.md`.
