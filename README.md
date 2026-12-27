# Isle

Isle is a small black pill at the top of the screen that shows what is going on right now: the
music that is playing, a volume change, a timer, a build, a download, which app is using the
microphone. Click it and it opens into controls for that thing. Each kind of thing is a module
that you can switch on or off, and any script can post its own progress with the `isle` command.

![The pill shows the time, then a backup of photos whose progress lights its edge all the way round, then a banner that says 1,204 photos are saved, then the time again](docs/img/progress.gif)

It looks like a piece of black status glass: a rounded pill with a thin light outline and white
text. Progress is not a bar inside it. The outline itself lights up, so a build at 60% is a pill
whose edge is 60% lit. When a second thing is going on, a small round bubble sits beside the pill.
When nothing is going on, the pill shows the time.

![The pill while photos are backed up, its edge lit to 42%, 87% and 100%](docs/img/progress.png)

![Music plays: the pill, with the cover, the title and bars that move with the sound, opens into the view of the Media module (cover, title, position and playback buttons) and closes again](docs/img/music.gif)
![Home, with nothing going on, closes into the pill and opens from it again: tiles for sound, timers, load, privacy, drives, clipboard and shelf, and the quick actions](docs/img/home.gif)

These pictures come from the simulator, over a light and a dark background; what they show is made up.

With the taskbar at the top and its icons at the left, the pill sits in the middle of the taskbar.
With centered icons it hangs just below the taskbar. With the taskbar at the bottom it sits at the
top edge of the screen.

## Requirements

Windows 11. No administrator rights are needed.

## Getting it

Download `Isle-<version>-windows-x64.zip` from the
[latest release](https://github.com/Don-Keyman/isle/releases/latest), unpack it where you want Isle to live and start
`isle-app.exe`. Nothing is installed, and nothing else is needed.

The programs are not signed. The first start may bring up "Windows protected your PC": choose "More info", then "Run
anyway". To check the download before that, compare it with `SHA256SUMS.txt` from the same release:

```
Get-FileHash Isle-<version>-windows-x64.zip -Algorithm SHA256
```

Each release is built on GitHub from the tagged source; `.github/workflows/release.yml` is the whole recipe.

With [Scoop](https://scoop.sh), the same download comes with two commands:

```
scoop bucket add isle https://github.com/Don-Keyman/isle
scoop install isle
```

That puts `isle` on the `PATH` and Isle into the Start menu, under Scoop Apps. Quit Isle (`isle quit`) before
`scoop update isle`.

### Building it yourself

This takes a few minutes. You need git and [rustup](https://rustup.rs), and no Visual Studio. In PowerShell:

```
rustup toolchain install 1.97.0-x86_64-pc-windows-gnu --profile minimal --component llvm-tools
git clone https://github.com/Don-Keyman/isle
cd isle
rustup override set 1.97.0-x86_64-pc-windows-gnu
mkdir out\shim
copy "$(rustc --print sysroot)\lib\rustlib\x86_64-pc-windows-gnu\bin\llvm-ar.exe" out\shim\dlltool.exe
$env:PATH = "$PWD\out\shim;$env:PATH"
cargo build --release -p isle-win
```

The build needs a `dlltool.exe` on the `PATH`, and a copy of the toolchain's `llvm-ar.exe` under that name does the
job. It links with the `rust-lld` that comes with the toolchain. Copy `isle-app.exe` and `isle.exe` from
`target\release` to a folder of your choice.

## Start, stop, start with Windows

The folder you put Isle in holds two programs:

- `isle-app.exe` is the island. Start this one.
- `isle.exe` is the command line that talks to it. To type `isle` anywhere, add the folder to your
  `PATH`; otherwise run it from that folder.

While the island runs there is an Isle icon in the notification area of the taskbar. Click it to open
or close the island. Right-click it for Open, Settings, Start with Windows, Keep out of recordings and
streams, and Quit. "Start with Windows" is also in Settings, on the General page. `isle quit` stops the island too.

There is one island per login session. Starting `isle-app.exe` again opens or closes the one that is
running.

To update, quit Isle, replace both programs and start it again. Your settings stay.

## Using it

- **Click** the pill to open what it shows, or Home if there is nothing to open. Click elsewhere or
  press Escape to close it.
- **Right-click** the island for Home: the pill, or what has opened from it.
- **Turn the wheel** over the pill to switch between the things that are going on.
- **Click the bubble** to bring what it shows into the pill.
- **Drag files** onto the island to park them on the shelf.
- **Hold Ctrl and Alt and drag** the pill to move the island. It stays where you let go. Let go close to
  the left, the middle or the right of the top or bottom edge and it is exactly there, as if you had
  picked that place in Settings.

What you pick with the wheel or the bubble stays in the pill until it is over, or until something more
urgent than it begins. What was going on already when you picked does not push it aside.

Home shows the time, the date and a tile for each module that has one: sound, timers, load, drives,
quick actions and so on. The gear opens Settings, which has four pages: General (look, place and
behavior), Modules (the switches, and options under modules that have some), Shortcuts, and About.
Changes apply at once.

"Opacity" on the General page sets how solid the island is, shadow included, from 40% to 100% (solid, as it
is at first). In the settings file it is `opacity` under `appearance`, from 0.4 to 1. From Command Prompt:
`isle call shell config.set "{\"path\":\"appearance.opacity\",\"value\":0.8}"`

**Keyboard.** An open view can be worked without the mouse. Tab goes to the next control and Shift+Tab to
the one before, round and round, and a ring marks the one you are on. Enter or Space presses it as a click
would: a tile opens, a switch flips. On a slider, Left and Right move it, and Home and End go to its ends.
Escape closes the view. The ring appears when you press Tab and goes away when you click.

The keys work in a view that has the keyboard: one you opened with a click or with a shortcut.
A view opened from the tray icon, by a command or on hover does not take the keyboard until you click in
it. It closes
shortly after the pointer leaves it, or after eight seconds if the pointer never gets there.

If the island is gone:

- Click the tray icon, or run `isle toggle`. This also works when "When idle" is set to Hidden.
- A fullscreen app or the lock screen hides it. It comes back afterwards.
- "Keep out of recordings and streams" also hides it from you in a remote or streamed session, together
  with Settings. The menu of the tray icon stays visible: right-click the icon and switch it off there. Or in
  Command Prompt:
  `isle call shell config.set "{\"path\":\"behavior.exclude_from_capture\",\"value\":false}"`
- If it is somewhere you do not want it, pick a Screen edge and an Alignment in Settings: that puts it
  exactly there, whatever a drag or the settings file (`offset_x` and `offset_y` under `placement`) had
  added. It cannot be taken off the monitor. With more than one monitor, `monitor` beside the offsets says
  which one the island is on: `"primary"`, or `"pointer"` for the one the pointer is on.

## Modules

| Module | What it shows | At first |
|---|---|---|
| Clock | The time while nothing else is going on; optionally the date and seconds | on |
| Media | What is playing, with cover, playback buttons, a position slider and bars that move with the sound | on |
| Sound | Volume and mute changes; opened, a volume slider per app and the choice of output device | on |
| Microphone | When the microphone is muted or live | on |
| Brightness | Sliders for the brightness of your monitors | off |
| Lock keys | Changes of Caps Lock, Num Lock and Scroll Lock | on |
| Timers | Up to 64 timers, and a stopwatch. Finished timers count until they are cleared | on |
| Live activities | Progress, messages and questions that scripts and tools post with the `isle` command | on |
| App progress | Percentages found in window titles, and Explorer's file copies | on |
| Downloads | Browser downloads in progress and finished | on |
| System | Processor, graphics, memory and network load; optionally in the pill | on |
| Privacy | Which app is using the microphone, camera or location | on |
| Devices | Devices connected and removed, with an eject button for drives | on |
| Network | Joining a network, losing the internet and getting it back | on |
| Power | Charger and low battery notices on laptops | on |
| Peripherals | Battery levels of wireless devices | off |
| Clipboard | A short notice when you copy something, and the last 20 copies to choose from | on |
| Notifications | Notifications from other apps | off |
| Shelf | Files you parked by dropping them on the island | on |
| Quick actions | Keep awake, dark mode, lock, display off and screenshot | on |

## Live activities from the command line

```
isle run -- cargo build --release
isle notify "Backup finished" "1,204 photos saved" --color mint
isle timer 5m Tea
isle ask "Agent" "Delete 14 files in the build folder?" --button Allow --button Deny
```

The first shows a command for as long as it runs and says whether it succeeded. The second shows a
message, the third starts a timer. The fourth asks a question: the list of activities opens with the two
buttons, and the command waits for your click and prints the label of the button, so that a script or a
coding agent can act on your answer. [docs/LIVE-ACTIVITIES.md](docs/LIVE-ACTIVITIES.md) has the rest:
progress from a script or from another program's output, and the pipe behind it all.

For [Claude Code](https://claude.com/claude-code) there is a plugin that does this for you: what it works on,
its permission requests as questions with Allow and Deny, and when it is done.
[integrations/claude-code](integrations/claude-code/README.md) says how to install it.

## Shortcuts

No shortcut is set at first. In Settings, on the Shortcuts page, click a row (or go to it with Tab and
press Enter) and press the keys you want. Backspace clears the row. Keys that another action of Isle had
go to the new one. If Windows or another app already uses the combination, the row says so. A shortcut
needs Ctrl, Alt or Win, unless its key is a function key. A function key alone no longer reaches other
apps while Isle runs. Alt+F4 and Ctrl with a single letter are refused, because other apps need them.
These actions can have one, as long as their module is on:

- Island: open or close the island, open Home
- Microphone: mute or unmute
- Timers: start a 5 minute timer
- Clipboard: show recent copies
- Quick actions: keep awake, dark mode, lock, display off, screenshot

## What Isle keeps, and where

| Where | What |
|---|---|
| `%APPDATA%\Isle\config.json` | Your settings. Quit Isle before you edit this by hand. A file that cannot be read is set aside as `config.json.bad` and Isle starts with its defaults. Save it as UTF-8, with or without a byte order mark. |
| `%LOCALAPPDATA%\Isle` | `timers.json` (timers and the stopwatch), `shelf.json` (the shelf), `privacy-ignored.json` (apps you told Privacy to ignore), `progress-muted.json` (apps you marked as "Not progress") and `activities.json` (what scripts have on the island right now, with its texts). One that cannot be read is set aside as `.bad` too. |
| `%LOCALAPPDATA%\Isle\isle.log` | The log. At 1 MB it moves to `isle.log.1` and a new one starts. With the environment variable `ISLE_LOG=debug` it says more. |

The shelf stores where your files are, never the files themselves. Clearing the shelf deletes nothing.

Clipboard history stays in memory and is gone when Isle quits. The pictures of windows in App progress stay
in memory too, and only while its view is open. Copies that a program marks as private, as password
managers can, are not recorded. The log takes lines from Isle's own code
only, and they do not hold the text of your clipboard or notifications. With `ISLE_LOG=debug` or `trace` an error
in it can quote a part of what a program sent to Isle, and it names your paired devices.

Isle sends nothing anywhere. It has no telemetry, no update check and no code that talks to the
internet. The `isle` command reaches the island through a local pipe that is open to programs of your
own Windows account and to Windows itself, not to other users or other computers. Any program that runs
under your account can use it as the `isle` command does: post activities, change settings, or quit Isle.
[SECURITY.md](SECURITY.md) has the details, and says how to report a problem.

## Known limits

**On the screen**

- The glass is black. With a lower "Opacity" what is behind it shows through, but a window of this kind
  cannot blur it. Text and pictures on the island fade along with the glass.
- The island hides while a fullscreen app is in front on the main screen, unless you switch that off in
  Settings. Until the app is gone, the tray icon and shortcuts cannot open it either. If you click over
  to another screen while a game stays fullscreen, the island may come back over the game.
- A banner that comes up while the island is hidden, or while Home or a view is open, can run out before
  you see it. Endings and messages of scripts are shown one after another, each for its full time, but when
  more than eight wait, the oldest successes are left out, and without any the oldest messages and
  cancelled ones. A timer still plays its sound and stays listed as done.
- The wheel over the pill switches activities. It does not change the volume.
- Screen readers such as Narrator do not read the island. In a view the keyboard reaches every control
  but two: on the shelf, "show in folder" and "remove" appear only under the pointer.
- Motion costs processor time: on a fast desktop PC with a 2560x1440 monitor, 3 to 4% of one core while a lit
  edge travels, and about 0.1% at rest. Over 18 hours of music, with the island mostly left alone, it was 1.1%
  on average. Two switches end it: "Bars move with the sound" under Media in Settings, and "Reduce motion" on the
  General page.

**Progress and downloads**

- Downloads show size and speed, not a percentage, because the partial file does not say how large it
  will get. Only the Windows Downloads folder is watched. A download that stands still for two minutes
  is hidden until it moves again.
- App progress reads window titles. An app that shows progress only on its taskbar button is not
  noticed. A percentage must rise for at least 5 seconds before it is shown, and is hidden after a minute
  without a rise.
- If something that is no progress shows up all the same, "Not progress" on its row hides that app. The
  button is on rows that come from a window's title, not on Explorer's file copies. While an app is hidden
  this way, Home has an App progress tile. It opens the App progress view, where "Show" beside the app
  brings it back.
- Some windows give no picture: minimized ones, those of apps run as administrator, and those that
  block screen capture, which come out black.
- Live activities that run come back when Isle starts again in the same Windows login, after an update say. After
  a logout or a restart of Windows they are gone, and so are messages and the banners of endings.

**Clipboard, notifications and shelf**

- Images in the clipboard history can be looked at but not copied again. The same goes for texts over 1 MB
  and for copies of more than 1,000 files.
- Notifications need your permission in Windows, asked for from the tile on Home. If Windows blocks
  access, the tile leads to its settings. A click on a banner puts it away and does not open the app.
  Notifications that arrive while the island is hidden are not shown later.
- Files can be dragged off the shelf one at a time. A file dropped while another view is open is kept, but
  nothing on screen says so. A file that was deleted leaves the shelf the next time you open it; files
  on a drive that is unplugged stay.

**Devices**

- Brightness works only for monitors that accept it over their cable (DDC/CI), and does not notice
  changes made with the monitor's own buttons.
- Battery levels come from Bluetooth devices that report one to Windows, and from Razer wireless
  devices. A sleeping mouse does not answer.
- When several devices arrive at once, only the last is announced. Network changes in the first 20
  seconds after the start are not announced, and neither are VPN changes.
- Isle was made for a desktop PC. The battery notices have not been tried on a laptop.

**Shortcuts and starting**

- A combination that Windows or another app already uses does not work in Isle. The Shortcuts page marks
  it. Punctuation keys cannot be used.
- On keyboards with AltGr, a shortcut with Ctrl, Alt and a letter takes away the character AltGr types
  with that letter.
- If you move the folder, switch "Start with Windows" off and on again so that it finds the new place.

## Removing it

1. Switch off "Start with Windows" in the tray menu.
2. Choose Quit in the same menu.
3. Delete the folder you put Isle in, `%APPDATA%\Isle` and `%LOCALAPPDATA%\Isle`.
4. If you added that folder to your `PATH`, take it out again.

## Working on it

`crates/isle-core` is everything that is not Windows: drawing, the island's behavior, the modules and a simulator that
plays scripted scenes and writes each as a picture. It builds and runs on Linux too. `crates/isle-win` is the window,
the tray, the command line and everything that listens to Windows.

[docs/DEVELOPING.md](docs/DEVELOPING.md) says how to build, test and look at it, [docs/MODULES.md](docs/MODULES.md) how
to write a module, [docs/DESIGN.md](docs/DESIGN.md) what the design is, [docs/BACKLOG.md](docs/BACKLOG.md) what is
open, and [CONTRIBUTING.md](CONTRIBUTING.md) how to take part.

## License

Isle is under the [MIT License](LICENSE).

## Third-party notices

The icons are from the Lucide icon set, under the ISC License, copyright Lucide Icons and
Contributors. Some of them derive from the Feather project, under the MIT License, copyright Cole Bemis.
The full text is in `assets/icons/LICENSE`.

The programs contain code from these Rust crates, with the licenses their own manifests state. The full
license texts are in the crates' source packages, except for harfrust, whose package has none.

| License | Crates |
|---|---|
| MIT or Apache-2.0 | arrayvec 0.7.9, bitflags 2.13.2, cfg-if 1.0.5, cosmic-text 0.19.0, crc32fast 1.5.6, data-url 0.3.2, fdeflate 0.3.7, fearless_simd 1.4.0, filtra 0.1.1, filtra_core 0.1.1, filtra_kernels 0.1.1, filtra_types 0.1.1, flate2 1.1.11, font-types 0.11.3 and 0.12.7, itoa 1.0.19, kurbo 0.13.2, linebender_resource_handle 0.1.1, log 0.4.35, memmap2 0.9.12, once_cell 1.21.4, png 0.18.1, polycool 0.4.0, rangemap 1.10.0, read-fonts 0.37.0 and 0.47.0, resvg 0.51.0, roxmltree 0.21.3, rustc-hash 2.1.5, serde 1.0.230, serde_core 1.0.230, serde_json 1.0.157, simplecss 0.2.2, siphasher 1.0.5, skrifa 0.40.0 and 0.50.0, smallvec 1.16.7, smol_str 0.3.7, stable_deref_trait 1.2.1, svgtypes 0.16.2, swash 0.2.11, sys-locale 0.3.2, ttf-parser 0.25.1, unicode-bidi 0.3.18, unicode-script 0.5.9, unicode-segmentation 1.14.0, usvg 0.51.0, windows 0.101.0, windows-collections 0.101.0, windows-core 0.101.0, windows-future 0.101.0, windows-link 0.101.0, windows-numerics 0.101.0, windows-reference 0.101.0, windows-result 0.101.0, windows-strings 0.101.0, windows-threading 0.101.0, windows-time 0.101.0, yazi 0.2.2, zeno 0.3.3 |
| MIT | core_maths 0.1.1, float-cmp 0.9.0, fontdb 0.23.0, harfrust 0.5.2, imagesize 0.15.0, libm 0.2.16, pico-args 0.5.0, rgb 0.8.53, simd-adler32 0.3.10, strict-num 0.1.1, zmij 1.0.23 |
| BSD-3-Clause | tiny-skia 0.12.0, tiny-skia-path 0.12.0 |
| Unicode-3.0 | yoke 0.8.4, zerofrom 0.1.8 |
| Zlib | foldhash 0.2.0, slotmap 1.1.1 |
| Zlib or Apache-2.0 or MIT | bytemuck 1.25.2, tinyvec 1.13.3 |
| 0BSD or MIT or Apache-2.0 | adler2 2.0.1 |
| Apache-2.0 | unicode-linebreak 0.1.5 |
| Apache-2.0 or GPL-2.0-only | self_cell 1.3.0 |
| BSD-2-Clause | arrayref 0.3.9 |
| MIT or Zlib or Apache-2.0 | miniz_oxide 0.8.9 and 0.9.1 |
| Unlicense or MIT | memchr 2.8.4 |

These crates only take part in the build:

| License | Crates |
|---|---|
| MIT or Apache-2.0 | proc-macro2, quote, serde_derive, syn, windows-implement, windows-interface |
| Zlib or Apache-2.0 or MIT | bytemuck_derive |
| (MIT or Apache-2.0) and Unicode-3.0 | unicode-ident |
| MIT | synstructure |
| Unicode-3.0 | yoke-derive, zerofrom-derive |

`Cargo.lock` also names these, which are not used on Windows or only in a build: autocfg 1.5.2, euclid 0.22.14,
libc 0.2.192, num-traits 0.2.19 and version_check 0.9.5 (MIT or Apache-2.0), fontconfig-parser 0.5.9 (MIT), and
zlib-rs 0.6.10 (Zlib).
