# Isle: design

A Dynamic-Island-style surface for Windows 11 in Rust: what it is meant to be, how it is
built, and why. [MODULES.md](MODULES.md) is the guide to writing a module.

## What it is

A small black glass pill at the top of the screen that shows what is happening right now
(music, a timer, a download, a volume change, a build) and opens into controls when
clicked. Each kind of thing it can show is a module the user can switch off.

The reference PC, for which sizes and measurements hold: Windows 11, one 2560x1440 monitor
at 165 Hz and 100% scaling, **taskbar on the top edge with left-aligned icons**. The
display mode and the default audio device may change at runtime, as they do when a PC is
streamed to another device, and games run fullscreen.

## Goals

- Looks and moves like one object: springs, a liquid split/merge, no popping.
- Never in the way: no focus stealing, gone entirely during fullscreen apps, near-zero
  CPU when nothing is moving.
- Useful with zero setup: media, volume, timers and progress work the moment it starts.
- Every feature is a toggle. Settings live inside the island.
- Scriptable: anything can post a live activity through the `isle` command.

## Not doing

- No admin rights, drivers, DLL injection or hooks into other processes.
- No network listeners and no telemetry. Control is a local named pipe.
- Laptops are not the target: battery and panel-brightness paths exist but are untested.

## Approaches considered

1. **CPU renderer + layered window (chosen).** tiny-skia and a small distance-field
   compositor draw into a buffer; `UpdateLayeredWindow` shows it. The identical renderer
   runs on Linux, so the whole UI is developed and visually checked headless, and only a
   thin layer is Windows-specific. Cost: no real blur, CPU work scales with island area
   (small).
2. GPU renderer (Direct2D/wgpu + DirectComposition). Nicer effects, but nothing can be
   tested without a Windows PC, and the output cannot be looked at headless.
3. Web view shell (WebView2/Tauri). Fast to style, but hundreds of MB of RAM for a pill
   and focus/transparency quirks. Not "in Rust" in any meaningful sense.

## Architecture

```
            SysEvent                     Command
 providers ----------> +-------------+ ----------> host (executes, routes to providers)
 shell (input) ------> |  isle-core  |
                       |  App        | --Frame---> shell (presents)
                       +-------------+
```

- **isle-core** (pure Rust, runs anywhere): geometry, springs, renderer (`gfx`), widgets
  (`ui`), the island state machine (`shell`), modules, config, IPC protocol, and `App`,
  the headless application. Also the simulator `isle-sim`, which plays scripted events
  and writes PNG contact sheets.
- **isle-win**: the window and run loop (`shell`), everything around it (`host`: provider
  manager, command execution, pipe server, tray, hotkeys, autostart, logging), and one
  provider per `Capability` (`providers/*`). Binaries: `isle-app.exe` (the island, no
  console) and `isle.exe` (command-line client and provider probes).

The contract is `crates/isle-core/src/sys/` and the public API of `app.rs`. Coordinates
crossing it are physical pixels relative to the island monitor's top-left.

### Window

One top-level window: layered, tool window, topmost, no-activate. Each frame the core
returns pixels plus an origin; the shell presents them atomically with
`UpdateLayeredWindow`, moving and resizing the window to exactly the frame. Pixels with
zero alpha pass clicks through; `WM_NCHITTEST` asks `App::hit_test`.

- While collapsed the window never takes focus. When opened by click it activates so
  keys work and a click elsewhere (focus loss) closes it. Focus goes back to the
  previous window on close.
- While animating: update, render, present, `DwmFlush` per frame. Idle: block in the
  message loop until an event or `Update::next_wake`.
- `Update::visible == false`: the window is hidden (not just transparent), so it cannot
  cost a fullscreen game its direct flip.
- Re-asserts topmost when the taskbar jumps above it. Recomputes `DisplayInfo` on
  display, DPI, work-area or taskbar changes and after Explorer restarts.

### Placement

Core decides from `DisplayInfo` + config. Default: top center. If the taskbar is on the
top edge and its icons are left-aligned, the pill sits centered **in** the taskbar strip
and panels grow downward from it; if icons are centered it hangs just below the bar.
Options: monitor (primary / pointer), edge (top / bottom), alignment, offsets, taskbar
mode (auto / over / avoid).

### Activities and presentations

A module publishes zero or more **activities**. An activity is live (music playing, a
running timer) or transient (a volume change, a finished download; it expires). The
island shows one **primary** activity; a second live one shows as a detached bubble that
splits off the pill; transients take over the pill and hand it back.

Presentations a module draws: **compact** (in the pill), **minimal** (in the bubble),
**banner** (a transient that needs more room than the pill), **expanded** (the
interactive panel). With nothing to show, the idle style applies (clock, empty pill, or
hidden).

Interaction: hover = slight swell. Click = expand the primary activity (or Home if none).
Right-click = Home (module tiles, quick actions, settings). Wheel over the pill = switch
primary activity. Escape or click-away = collapse. Files dragged onto it = shelf.

### Modules

| id | shows | capability | default |
|---|---|---|---|
| clock | time and date when idle | | on |
| media | now playing, cover, transport, scrubber, spectrum bars | Media, Spectrum | on |
| volume | output volume/mute changes; expanded: per-app mixer and output switcher | Volume, AudioSessions, AudioDevices | on |
| mic | mic mute state and toggle | Mic | on |
| brightness | monitor brightness (DDC/CI) | Brightness | off |
| lockkeys | Caps/Num Lock changes | LockKeys | on |
| timers | timers, stopwatch | | on |
| activities | live activities posted over IPC | | on |
| progress | progress scraped from window titles and Explorer copy dialogs | WindowProgress | on |
| downloads | browser downloads in flight and finished | Downloads | on |
| stats | CPU, GPU, RAM, network | Stats | on |
| privacy | which app is using mic, camera, location | Privacy | on |
| devices | device connected/removed, eject drive | Devices | on |
| network | connectivity changes | Network | on |
| power | battery and AC (laptops) | Power | on |
| peripherals | wireless peripheral batteries | Peripherals | off |
| clipboard | copy pulse and recent history | Clipboard | on |
| notifications | other apps' toasts | Notifications | off (needs a one-time Windows consent) |
| shelf | files parked by drag and drop | | on |
| quick | keep awake, dark mode, lock, display off, screenshot | Theme | on |

### Live Activities (the flagship)

`isle activity start|update|end`, `isle notify`, `isle ask` (a question with up to three
buttons: prints the label of the one that is clicked), `isle run -- <command>` (wraps any
command: elapsed time while it runs, success or failure when it ends) and `isle pipe`
(reads stdin, turns any `NN%` it sees into progress). All of it is JSON lines over
`\\.\pipe\isle-<session>`, so scripts can skip the CLI. Automatic capture covers what
cannot be instrumented: percentages in window titles, Explorer file operations, browser
downloads.

## Look

The subject is hardware status glass: the black OLED strip on a pump block or a stream
deck, not an app window.

- **Glass** `#000000`, true black, with a one-pixel inner hairline (white at 12%) so it
  reads on dark wallpapers and on the taskbar. A soft distance-based shadow below.
- **Ink** `#F5F5F7` primary text. **Mute** `#9A9AA2` secondary text.
- **Signals**, one per activity, never decorative: Amber `#FFB020` (time), Mint `#3DDC97`
  (live sensor, success), Sky `#4CC2FF` (progress), Coral `#FF5A5F` (muted, failed),
  Violet `#B18CFF` (media when the cover gives no color). Media otherwise takes its
  signal from the cover art.
- **Type**: Segoe UI Variable (the OS face, so the island reads as part of Windows),
  semibold for the primary line, regular for the secondary. Numerals are tabular. Sizes
  at 1x: 11, 12.5, 13.5, 15, 20, 34. No monospace, no all-caps labels, no dot-separated
  meta strings.
- **Shape**: collapsed pill is 34 high (fits the 48 px taskbar with 7 px to spare) and
  fully round. Panels use radius 30; controls inside use 16 and 10. The glass is the
  only chrome: no cards with borders or shadows inside it; interactive tiles are a 7%
  white fill.
- **The one loud thing: edge progress.** Progress is not a bar inside the pill. The
  pill's own hairline lights up along its perimeter, in the activity's signal color,
  with a brighter head. A download at 60% is a pill whose outline is 60% lit. It costs
  no interior space and reads from across the room.
- **Motion**: every size and position is a spring (about 0.38 s, slight overshoot).
  Content cross-fades and scales inside the glass; it never slides in from outside. The
  bubble separates through a liquid neck (smooth-min of two distance fields). Reduce
  motion swaps all of it for 120 ms fades.

Copy is plain and sentence case: "Hide during fullscreen apps", not "Fullscreen
Behavior Configuration".

## Testing

- Core: unit tests for logic; `isle-sim` scenarios render contact sheets that are looked
  at, not just diffed.
- Windows: `isle probe <provider>` prints a provider's events from the real machine.
  The running island takes synthetic input and state queries over IPC, and can save
  both its own frame and a real screen capture of its region.
- Soak: idle CPU, memory over time, behavior across a display-mode change and a
  default-audio-device change.

## Known limits accepted up front

- No true background blur (layered windows cannot have it); the glass is opaque unless
  "Opacity" is turned down, and then what is behind it shows through sharp.
- Browser partial files do not say how big the download will be: downloads show bytes
  and speed, not a percentage.
- There is no supported way to read other apps' taskbar progress; title scraping is the
  stand-in.
- Notification mirroring needs a Windows consent prompt the user must click once.
