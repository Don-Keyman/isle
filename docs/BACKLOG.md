# Isle 0.3.1: open items

What is known to be wrong, missing or unproven in 0.3.1. It was found by reading the code; an item marked as
measured or seen says so.

`core/` stands for `crates/isle-core/src/`, `win/` for `crates/isle-win/src/`. Line numbers are close and not exact:
the code has moved a little since they were taken. Each group starts with what a user is most likely to meet. "Not
settled" marks an item the code alone cannot decide, with what would settle it. Limits that were chosen on purpose are
listed too, and say so. The code has more of its own under `// shortcut:` comments (`grep -rn "shortcut:" crates`);
only the ones that matter most are repeated here.

## Island core and settings

- **Moving the island with Ctrl+Alt and a drag** (after 0.3.1) says nothing while it happens: the pointer keeps
  its arrow, and nothing in Settings or on Home tells that the gesture exists; only the README does. It starts
  on the pill only, not on the bubble and not while a view is open. A view that is already open on hover has to
  close first: Ctrl and Alt keep the pill from opening only when they are down before the pointer rests on it.
  Where it is let go close to the middle of the screen's height, a panel has half the screen to open into and
  no more. On a keyboard with AltGr, AltGr is Ctrl and Alt, so AltGr and a drag move it as well. The island
  stays on its monitor: a drag does not take it to another one. `core/shell/mod.rs` (`on_pointer`, `moving`),
  `core/shell/placement.rs` (`move_to`).
- **What stays in memory after use.** On a PC with an NVIDIA card the first opening of Home loads NVIDIA's library
  for the graphics load, about 20 MB that stay until Isle quits: loading and unloading it each time leaks inside
  the library (`win/providers/stats.rs`, `NVML`). The cache of laid-out text grows with every new text, a song's
  title say, to 2,048 entries, some 5 MB, and is then emptied whole (`core/gfx/text.rs`, `layouts`). In a run of 35
  hours on one PC, 0.3.1 held 40 MB of its own at rest without any growth, and went from 43 to 47 MB over some 26
  hours of music. That cache explains most of the rise; it was not seen emptying in the run, only in the simulator.
- **Opacity fades the text with the glass.** It is one alpha over the whole window, so at 40% the text is dim over
  bright or busy windows. Cure: draw the glass translucent in the core and leave what is on it solid.
  `win/shell/mod.rs` (the two presents), `core/config.rs` (`opacity`). Smaller things: the wheel over the slider
  scrolls the page, as with the modules' sliders; a hand-written 0.996 shows "100%" and a click on 100% then changes
  nothing (`core/shell/views/settings.rs`, `Setting::Opacity`).
- **Announcements are used up while nobody can see them.** A banner's time runs while a fullscreen app or the
  lock screen covers the island, or while a view is open. The ending of a script (also a failed one), a network
  or device notice and the end of a timer can pass unseen; a timer still plays its sound and stays listed as
  done. Expiry looks only at the clock: `core/shell/arbiter.rs:42`, `core/modules/activities.rs:516-539`.
  README and the guide say so. For notifications see their own item under Clipboard, notifications, shelf.
- **The lit edge that travels costs 3 to 4% of one core** for as long as work of unknown length has the pill
  (measured on a test island over 20 seconds each: 2.5%, 3.9% and 2.9% in three runs of the 0.3.0 and 0.3.1
  programs; an older note here said 5.9%, which none of them reached). `core/shell/mod.rs:1084-1094`,
  `core/gfx/glass.rs:401-546`. Left alone on purpose for this release, because the cut touches the whole render
  path. Where the time goes: about 84% of the pill's pixels get the full shading in every picture. The shadow
  picture carries the edge's glow, so both windows have to be presented while the edge travels. Ways to save:
  keep the terms that depend only on the shape between pictures and recompute only the lit band. A flag that
  says whether the shadow changed would help changes of content alone (music bars, a clock with seconds), not
  the edge. "Reduce motion" ends the cost today.
- **A fast wheel loses steps.** When several whole notches arrive before one update, each steps from the same
  activity, so they count as one. `core/shell/mod.rs:746-756` (`pick` does not move `roles.primary`). Seen as a
  quick spin over the pill that moves by one.
- **Settings are written on the island's thread, and the write waits for the disk.** A slow disk can hold up an
  animation, and with it everything else the island does. `core/config.rs:304-326`. Cure: hand the text to a
  helper thread; the newest wins and `quit` waits for it.
- **A tile that panics can cut off the rest of Home for one frame**, because a clip it pushed stays in force
  until the surrounding layer ends. `core/shell/host.rs:217-224`, `core/ui/mod.rs:463-467`. Cure: restore the
  clip depth after the guarded call.
- **Not every call into a module is guarded against a panic.** `new()` (`core/shell/mod.rs:291, 416, 452`) and
  `tile()` and `hotkeys()` as asked by Home and Settings (`core/shell/host.rs:165-174`) and by the hotkey sync
  (`core/shell/mod.rs:521`) are not. A panic there ends the island. All of them return constants or
  near-constants today. Leaving `new()` unguarded was accepted.
- **Text drawing after a caught panic was never examined.** If a module panics inside a text call, the text
  engine may be left in a half-changed state. `core/shell/host.rs:44`. Not settled: read what cosmic-text keeps
  across a panic, or force one in a test and draw afterwards.
- **The load readout says it began at time 0** (`core/modules/stats.rs:157`), so switching it on never ends the
  user's pick. It outranks only the clock, so nobody is likely to notice. Cure: note when it was switched on.
- **`Sim::key` asks the simulator's own copy of the focus flag** and not `state()["focus"]`
  (`core/sim/mod.rs:350-357`). If the two ever differ, a test sends keys the island would not get.

## Home and Settings views

- **On a test island, About names the wrong folder for the log.** It shows the data folder (`<profile>\data`), and
  "Open log folder" opens that; the log is `<profile>\isle.log`, one level up. Without a profile both are one folder.
  `core/shell/views/settings.rs` (About), `win/host/mod.rs` (`env`), `win/host/logfile.rs` (`init`).
- **Binding a combination takes it away from actions that are not on the page** (module switched off, id
  unknown), without a word. `core/shell/views/shortcuts.rs:166-170`. Switch the module on later and its
  shortcut is gone. Deliberate, and README says that keys go to the new action, but not that it reaches
  modules that are off. Open: whether it should.
- **The Shortcuts page explains too little.** Nothing at rest says that a row can be clicked
  (`core/shell/views/shortcuts.rs:183-190`). A press of Alt+F4 or of Ctrl with a letter is refused with the same
  text the row showed before, and no reason (`core/shell/views/shortcuts.rs:91-96`), so it looks as if the keys
  had not arrived.
- **Size does not show a hand-set value.** With `scale` 1.2 in the file, 115% is lit, and a click on it writes
  nothing, so the size cannot be made exactly 115% that way. `core/shell/views/settings.rs:247-254`.
- **Two lines of explanation can end in an ellipsis**: "Windows or another app already uses this." beside a
  combination of five keys (`core/shell/views/shortcuts.rs:34`), and the Clipboard module's line, which
  measures 358 of the 352 pixels it has in the simulator's fallback font (`core/modules/clipboard.rs:21`).
  The font of Windows was not measured for the second.
- **A module's slider can save a value a hair outside its limits.** The value is clamped and then rounded to four
  decimals. `core/shell/views/settings.rs:453-456`. No module has a limit with more decimals than that. Cure:
  clamp last.
- **No test draws a choice without entries or a slider whose limits are the wrong way round**
  (`core/shell/views/tests.rs:772`; a slider with equal limits is covered).
- **Small layout and test debts.** Home notes its tiles for the simulator through a thread-local in the product's
  drawing code (`core/shell/views/home.rs:14-17`). Two views tests leave a folder in the temp directory when an
  assertion fails early (`core/shell/views/tests.rs:364, 668`). The stand-in modules on the sheets still have
  old wording, "A pulse on copy" and "in flight" (`core/shell/views/standins.rs:99, 113`).

## Render kit

- **A press can start a drag of a shelf file instead of pressing its button.** The buttons "show in folder" and
  "remove" exist only while the pointer is over the file (`core/modules/shelf.rs:221-229`), and a click belongs
  to what is drawn where the press began (`core/ui/mod.rs:532-536`). If the island stalls and the pointer has
  left the file by the next frame, the button is not drawn, the file under it takes the press, and a file drag
  begins. Cure: draw the buttons' click areas also while a press that began on them is down.
- **The keyboard does not reach "show in folder" and "remove" on the shelf.** Tab stops at what is drawn, and the
  two are drawn only under the pointer. With keys a file can be opened and the shelf cleared; a file cannot be
  removed, shown in its folder or dragged out. Cure: draw the two for the marked file too, for which the kit must
  first say where the mark is (`Response` has no word for it, `core/ui/mod.rs`). README names the limit. Outside
  a view nothing takes keys: the bubble and a banner are clicked, and only the wheel changes what the pill shows.
- **Screen readers see nothing.** The keyboard's mark is only drawn: the window has no UI Automation tree, so
  Narrator reads neither the views nor where the mark is. Not in this version.
- **An arrow key moves a slider by 5% of its range, whatever the setting's step**, as a notch of the wheel does.
  Media's "Seconds to stay after a pause" goes 15 s a press though its steps are 5 s, so keys set only every third
  value (counted from where it stands, or from an end with Home or End). A step of a tenth of the range or more
  would not move at all; no option has one today. `core/shell/views/settings.rs` (`slider`),
  `core/ui/widgets.rs` (`slider`). Cure: give `Ui::slider` the step.
- **Tab goes by what the last frame drew, in the order it was drawn.** (a) The shelf draws only the rows in sight
  and one more either way (`core/modules/shelf.rs:176-179`): Tab goes on through all of them, but Shift+Tab from
  "Clear" lands on the last file drawn and not on the last file. (b) The mark on the slider of a muted app is as
  faint as the slider, being drawn in its layer (`core/modules/volume.rs:140`).
- **A list that changes in the frame of a press is hit in its new order.** The widget is found from the drawn
  layout of that frame, so the press can go to the row that has just moved there. `core/ui/mod.rs:525-558`.
  A drag that is already held is not affected.
- **Two blobs above each other lose the neck between them when the shadow is small.** Rows that neither blob
  reaches are skipped. `core/gfx/glass.rs:488-500`. The island never stacks its glass that way today. Cure: when
  `merge` is above 0, use the box around all blobs.
- **A blob of size zero still casts a shadow** and can leave a speck. `core/gfx/glass.rs:155-161, 427-431`. The
  island never makes one today.
- **The cache of shrunken pictures is limited by count (64), not by size.** `core/gfx/canvas.rs:500-506`. It is
  emptied when a view closes.
- **Test and layout debts.** The test that no shadow gets onto the glass picture covers one pill at 100% only; a
  merged pair and 150% are missing (`core/gfx/glass.rs`, `split_keeps_the_glass_layer_to_the_glass`).
  `distance` and `edge_distance` hold the same merge twice (`core/gfx/glass.rs:268-308`).

## Modules

### Scripts, app progress and downloads

- **The Claude Code plugin puts buttons only under a request of one short line in letters, digits and signs of
  the English keyboard.** The island shows one line under a title, and Allow under a command that is not shown
  whole would be an answer to something unread. A longer command, one of several lines, one with an umlaut or
  any other character beyond those, one that is to run in the background or outside the sandbox, and a tool
  that wants more than a yes or no get a message and wait in Claude Code. Way on: a question whose text runs
  over several lines, and a list of the characters that the island is sure to show as they are.
  `integrations/claude-code/hooks/isle-hook.ps1` (`$fits`, `$seen`, `$plain`).
- **`isle ask` cannot ask for `buttons_if_whole`**, the buttons that are only there under a question shown
  whole. Only a request over the pipe can. `win/cli/question.rs`.
- **Whether a question is shown whole is measured across, not down.** With many activities the list scrolls, and
  buttons can be on screen while the title of their question is above the edge. `core/modules/activities.rs`
  (`draw_block`).
- **The plugin learns that a request was answered in Claude Code from a line that Claude Code's documentation does
  not describe**: `"type":"call-started"` in the session's file. If a later Claude Code writes it differently, a
  question that was answered elsewhere stays on the island until the turn ends, and a click on it does nothing.
  Seen with Claude Code 2.1.358. The same file (`shortcut:`).
- **An event of Claude Code that falls into a restart of Isle is lost.** The script gives an island 0.3 seconds
  to answer when a prompt is sent or a turn ends. In the seconds of a restart the "Claude Code" activity that
  comes back can so outlive its turn, until the session's next prompt or the cross in the list. A request that
  waits for an answer is not affected: it waits 30 seconds for the island.
- **What runs now outlives a restart, also what nobody will ever end.** An activity whose script was killed used
  to go with the next restart of Isle; now it is back until the cross in the list, `isle activity clear`, or the
  next login. `core/modules/activities.rs` (`load`).
- **A failure can wait behind long messages.** Announcements take strict turns, so one `isle notify --seconds 60`
  holds back a failed build for a minute unless it is clicked away. `core/modules/activities.rs:520-524`.
  Accepted when the rule "one after another" was chosen.
- **Waiting failures have no limit.** A script that fails every second builds a queue that goes on for as long as
  it takes to show them all, four seconds each, and grows in memory. `core/modules/activities.rs:526-535`. Way
  out: `isle activity clear`. Accepted with the rule "a failure is never dropped".
- **An activity whose script was killed stays until someone dismisses it**, and starting its id again keeps the
  old progress, subtitle and running time. `core/modules/activities.rs:551-586`. It also happens by itself when
  a process id comes round again, since `isle run` and `isle pipe` use it as the id. The guide says so and gives
  the cure (`end --cancel` first).
- **A question can be answered only in the open list.** Nothing drawn in the pill or in a banner can be clicked,
  so the buttons are in the list alone (`core/modules/activities.rs:321-335`). The list opens by itself once,
  without the keyboard, and closes after 8 seconds if the pointer does not come: keys answer only in a list that
  was opened by hand. After that nothing calls the user back: the question is one pill among others, behind
  whatever has a higher priority, and a second question that arrives while the list is open gets only what is
  left of that time. Way on: buttons in the banner, once a banner can take a click.
- **A click on a question can reach nobody.** When the program that asked was killed, its question stays, and
  the label of the click waits until `clear`, the next start of that id, or 64 newer answers
  (`core/modules/activities.rs:676-683`). Nothing on the island says that nobody is listening. The guide says so.
- **The list of finished downloads opens only while another download is running.** The "Downloaded" banner is the
  way to the file for 5 seconds; after that there is none until the next download.
  `core/modules/downloads.rs:238-251`. Cure in the same style as App progress: a tile on Home.
- **Some downloads end without a word.** One that stood still for two minutes and then finishes between two looks
  is never announced (`core/scrape.rs:181, 268`). Neither is the merged file of a yt-dlp download, because that
  one has no partial file of its own (`core/scrape.rs:212-219, 266-268`).
- **A finished download can be announced under the wrong name.** If its exact name does not turn up, any new or
  changed file that is at least as large is taken for it: with two that end in the same second, the other one's
  file, or an unrelated file whose date alone was touched. "Show in folder" then leads to that file.
  `core/scrape.rs:246, 258-264`.
- **The speed reads 0 for up to 5 seconds after a download starts over from nothing.**
  `core/scrape.rs:190-199`.
- **Rows keep the order Windows reports the windows in**, so two copy dialogs can swap places in the App progress
  view. `core/modules/progress.rs:194-196`.
- **A file of 1 to 51 bytes is shown as "0.0 KB".** `core/modules/activities/kit.rs:119-131`.
- **Layout debts.** The kit has its own copy of the island's numbers for the traveling segment and of the widest
  banner, 440 (`core/modules/activities/kit.rs:22-29`, `core/shell/mod.rs:52-55, 1028`): change one and the bubble
  no longer moves like the edge. The icon for a message in the open list can never be drawn, since messages are
  not in the list (`core/modules/activities.rs:278`, `ranked`). The activities, downloads and progress views
  repeat the same scroll preamble, and their tests the same helpers.

### Media and sound

- **The music bars stand still and set off again after everything that covers the pill for more than half a second**,
  because the sound capture stops and starts. `core/modules/media.rs:66-70, 241`. Stopping no longer holds up the
  island, which was the reason for waiting that long.
- **Silence under a cover keeps the capture open.** The countdown runs only on frames of sound, and none come while
  the player is silent. `core/modules/media.rs:196-200, 234-237`. Costs a little processor time, not a wrong picture.
- **A drag of the master volume goes on on another device** when the default output changes during it: the next
  move sets the new device's volume. `core/modules/volume.rs:230-238` (the slider's id is always "master").
  Cure: make the device's id part of the slider's.
- **Muting the microphone in the Sound view is announced as if it came from outside**: close the view within two
  seconds and the pill says "Microphone muted". `core/modules/mic.rs:71-86`. The module API has no way to tell a
  module what another one sent; a hook `sent(from, command)` would do.
- **Two sessions of one app count as one.** The second is not shown, and commands go to the first.
  `core/modules/media.rs:255-258`, `win/providers/media.rs:492`. Windows gives both the same id.
- **The player can reopen on the session it showed last** instead of the one on the island, if it is opened
  again before the island has drawn the pill (through another module's banner). `core/modules/media.rs:675-679`.
- **The level bar can blink on a jump straight to 0%.** The bar follows a spring that swings a little past its
  target, and any value above 0 is drawn as a dot. `core/modules/volume.rs:109-111`,
  `core/ui/widgets.rs:247-249`. Not settled: render the pill frame by frame from 50% to 0%.

### Clipboard, notifications, shelf

- **Notifications run out behind an open view.** Their queue stops only for a fullscreen app or the lock screen
  (and is emptied then), not while Home or another view is open. `core/modules/notifications.rs:76-95`. They are
  still in Windows' own list.
- **With the Notifications module off, nothing in Isle says whether Windows would allow it.** It is off by default,
  and the tile that asks for permission appears only once it is on. `core/modules/notifications.rs:187-223`.
- **"Allow in Windows" can be pressed again while Windows is asking.** `core/modules/notifications.rs:209-216`.
- **Pictures in the clipboard history can be looked at and not put back.** Accepted: keeping them whole costs tens
  of megabytes each. `win/providers/clipboard.rs`, `Store::remember`.
- **Two clicks on the same clipboard entry cannot be told apart.** Answers are matched by the entry's number only, so
  with a slow first answer the first settles the second click and the real second answer is ignored: "Not put back"
  can stay although the entry is there. `core/modules/clipboard.rs` (`ClipboardRestored`). Cure: count the requests.
- **A copy made in another app while a restore waits for its answer gets no notice of its own.** It is in the
  history. Accepted: a "Copied" there would read as the answer. `core/modules/clipboard.rs` (`copied`).
- **A file dropped while another module's view is open is kept without a sign.** `core/modules/shelf.rs:336-351`.
  Accepted for this version; README says so.
- **The shelf can forget a file that is still there.** (a) The path is judged by the drive it is spelled with, so a
  file behind a junction to an unplugged drive counts as deleted (`core/modules/shelf.rs:254-266`). (b) Another
  disk that gets the same drive letter makes all entries of the old one look deleted (same place). (c) An answer
  that arrived after the view closed is acted on at the next opening, also for a file that has come back since
  (`core/modules/shelf.rs:127-147`). (d) A file dropped again during the check is protected only under the same
  spelling, while the shelf treats `c:\` and `C:\` as one (`core/modules/shelf.rs:345`). Only the entry is lost,
  never the file.
- **A shelf of thousands of very long paths comes back empty.** It holds 5,000 entries, and a file over 4 MB is not
  read back but set aside as `.bad`. `core/modules/shelf.rs:39-40`, `core/modules/state.rs:12, 104`.
- **A preview cut at 24 characters can split an emoji** that is made of several. `core/modules/clipboard.rs:59-65`.
  Cure: cut between grapheme clusters.
- **Minor.** Abandoned checks go on through their whole queue, and one check can save the file several times
  (`core/modules/shelf.rs:143-146, 287-293`). Tiles with a one-line name look top-heavy (`core/modules/shelf.rs:219`).

### Timers and quick actions

- **A finished timer disappears when a later one ends**, also while the open view shows it.
  `core/modules/timers.rs:312-314`. The guide mentions the first half.
- **Two quick clicks on Dark mode count as one.** Both send the same value, because the module waits for Windows
  to report. `core/modules/quick.rs:77`. Cure: note the new value when sending.
- **A stopwatch paused above 99:59:59 is cut to that at the next start.** `core/modules/timers.rs:205`.
- **Labels read from `timers.json` are not trimmed or cut** as those from the pipe are
  (`core/modules/timers.rs:196-210`). Matters only for a file edited by hand.
- **Minor.** A test still calls a clock that is not a wall clock `wall` (`core/modules/timers.rs:943`).

### Privacy, devices, network, load, brightness

- **The privacy banner can leave out a short use.** The past tense comes only when an app has stopped using
  everything. If it uses the camera for a moment and goes on using the microphone, the banner changes to "is using
  the microphone" and the camera is no longer mentioned. `core/modules/privacy.rs:212-221`.
- **Changes of brightness made with the monitor's own buttons are not noticed**, so the level on Home can be wrong
  until the next set. `win/providers/brightness.rs:3-4`. Deliberate, since asking makes some monitors flicker;
  README says so.
- **Brightness with three or more monitors shows no names**, so the sliders cannot be told apart.
  `core/modules/brightness.rs:133-140`.
- **"Disconnected" can come for a device nobody was told about**, or come twice. The module drops a repeat only for
  the device it announced last. `core/modules/devices.rs:53-58`.
- **A network joined in the first 20 seconds can be forgotten** when a VPN reports after it: each report in that
  time wipes the one before. The next real network is then taken as the starting point and not announced.
  `core/modules/network.rs:124-133`.
- **The graphics card's line is drawn straight across times without a reading.** `core/modules/stats.rs:76-98`.
- **Tests and layout.** No test switches all six modules of this group off and on again. Helpers that three other
  modules use live in `core/modules/devices.rs:226-305`.

## Windows shell and host

- **A library's own warnings and errors do not reach the log**, because it takes lines from Isle's own code only.
  `win/host/logfile.rs` (`own`). Accepted: libraries also log private text.
- **Dragging a file off the shelf can freeze the island** if the file is on a network share that is away: the disk is
  asked on the island's thread, and it stands still until the network gives up. Dragging in no longer does this.
  `win/host/dnd.rs:228-241`. Cure: build the data object on a thread of its own.
- **During any drag out the island stands still** and answers no request. `win/host/dnd.rs:55-78`. By design of the
  drag loop of Windows.
- **With several monitors, a game that stays fullscreen while another screen has the focus gets the island on top of
  it.** Only the foreground window on the main monitor is looked at. `win/providers/presence.rs:91-105, 127-146`.
  Accepted: made for one monitor. README says so.
- **Full-screen overlays hide the island.** The snipping tool and the Game Bar come to the front and cover the monitor,
  which looks like a fullscreen app. `win/providers/presence.rs:127-156`. Which overlays do it was not listed.
- **With a taskbar that hides itself, a maximized window without a normal title bar counts as fullscreen**, and the
  island goes. `win/providers/presence.rs:144-145`.
- **A fullscreen Store app may be missed**, if its frame window belongs to Explorer or is reported as hidden.
  `win/providers/presence.rs:134-138, 151-156`. Not settled: run one, and read `isle probe presence`.
- **A taskbar that hides itself may be looked for on the wrong monitor.** Slid out of sight it lies almost wholly
  beyond the edge, and with a second monitor there it is taken to be on that one; the pill then behaves as if there
  were no taskbar. `win/shell/display.rs:53-58`.
- **The taskbar of a second monitor is not known**, so an island placed there does not dodge it.
  `win/shell/display.rs:51-52`.
- **The shadow can go wrong on its own.** Its picture is not tried again after a failed present
  (`win/shell/mod.rs:413-419`); a failure to keep it out of recordings is ignored, and the shadow would then show
  in the recording (`win/shell/mod.rs:875-884`); and its window lets Windows resize it when the scale changes
  (`win/shell/mod.rs:210-212`), until the next picture.
- **With the monitor asleep the island goes on drawing.** Music bars and a traveling edge keep their 60 pictures a
  second and the sound capture stays open, because nothing tells the island that the display is off. This is on
  purpose: for a short while the presence provider reported a display that is off as a locked session
  (`win/providers/presence.rs`), which would have hidden the island from a stream that shows the desktop on a
  virtual display while the monitor sleeps. Windows' display power state cannot tell the two cases apart. A cure
  would need a signal that really means "nobody can see the desktop".
- **The loop has no brake if the compositor stops waiting and a picture takes more than 2 ms.** It then draws as fast
  as it can. `win/shell/mod.rs:451-467`. Not settled: watch the processor time with the display asleep and an edge
  traveling.
- **A setting changed just before sign-out can be lost** if Windows' message arrives while a picture is being drawn:
  the save then waits for the loop, and Windows may end the process first. `win/shell/mod.rs:519-527, 744-747`.
- **A start of a drag can be refused without a sign** while a window of an app run as administrator is in front,
  because Windows then reports the button as up. `win/host/dnd.rs:61-67, 94-99`. Not settled: try it.
- **Dragging out works with the main button only.** `win/shell/mod.rs:544`.
- **The island window destroyed during a drag out keeps its drop registration until later**; only a warning in the log.
  `win/host/dnd.rs:81-91`, `win/shell/mod.rs:201`.
- **A slow writer can lose its connection in the middle of a line** when all 64 places are taken: it counts as silent
  until its newline has arrived. The file's header claims the opposite. `win/host/pipe.rs:4-7, 373-381`.
- **A provider that dies at every start fills the log**: three lines every 30 seconds, for as long as Isle runs.
  `win/host/mod.rs:281-285, 297`, and the provider's own reason. Cure: say it once per streak.
- **Every movement of a drag over the island copies the whole list of paths.** `win/host/dnd.rs:155`. Noticeable
  only with thousands of files.
- **Test islands** (`ISLE_PROFILE`). They ask the real mouse for its battery, and several at once can make one time out
  for a minute; a named mutex around each query would do. The lock there is only within one process
  (`win/providers/peripherals.rs:26-31`). Two spellings of one folder (junction, `subst`, short name) are two islands
  (`win/host/profile.rs:21-41`). They really keep the PC awake when told to, until they end
  (`win/host/profile.rs:49-54`). `debug` input is answered "ok" before the island has taken it, and the error of
  `debug shot` repeats the full path (`win/host/debug.rs:19-26, 117`).
- **Missing tests.** `Shell::new` taking the profile flag from the host (tests overwrite it,
  `win/shell/mod.rs:984-988`). The branch for a core that does not agree to quit (`win/shell/mod.rs:513-516`). A
  write on the pipe that is cancelled halfway (`win/host/pipe.rs:211-226`). The refusal of a drag with the button up
  was never seen failing without its guard, and "This PC" may be refused only because the test's data object
  never carries files (`win/host/dnd.rs`, last tests). The two cache-file patterns in `crates/isle-win/tests/profile.rs:66-79`
  accept a little more than the comment says.
- **Layout.** `win/shell/mod.rs` has 1,278 lines and holds the steps of the test harness; the exit watchdog is switched
  off by `if !cfg!(test)` (`win/host/mod.rs:359`); `Host` does not stop the pipe and tray threads, which end with the
  process (`win/host/mod.rs:414-418`).

## Providers

### Media, sound, microphone

- **A microphone that opens and cannot be read leaves no line in the log**, though it now puts "another not
  reachable" on screen. `win/providers/audio.rs` (`Defaults::read`). The rule for what the microphone line says is
  written twice, in `core/modules/mic.rs` (`notice`) and `core/modules/volume.rs`; a method on `MicState` would
  make it one.
- **The place in a track may jump ahead by the length of a pause.** After a resume the provider adds the time since the
  app last reported its place. An app that does not report on resuming gets the whole pause added.
  `win/providers/media.rs:545-556`. Not settled: pause a browser and a music app for a few minutes, resume, and read
  `isle probe media`.
- **The Media module can stay empty until Isle restarts.** If the Windows process behind media sessions dies while no
  session is shown, nothing reads and so nothing notices. `win/providers/media.rs:143-146, 228`. Rare. Cure: a slow
  check now and then that feeds `is_dead`.
- **One broken session makes the provider start over every second.** A session that keeps answering with a dead-server
  error has the manager opened again at most once a second, without ever backing off, and every time all titles and
  covers are read and decoded again. The same rereading happens at every event while one session refuses its
  handlers. `win/providers/media.rs:38-40, 129-141, 429-441, 470-472`. Costs processor time for as long as it lasts.
- **A restart of the Windows audio service may leave volume and microphone at their old values.** The provider waits
  for an event, and the service that would send it is a new one. `win/providers/audio.rs:320-321`. The microphone
  pill would then speak for a state that is not true. Not settled: restart the service with the island running and
  change the volume.
- **A seek is not reported for a source that gives a place but no length.** `win/providers/media.rs:596-600`. The player
  shows no slider for such a source, so little is lost.
- **A handler left behind.** If a session accepts the first of three registrations and refuses the next, the first is
  not taken back. `win/providers/media.rs:286-301` (`Hub::open` at 244 has the same). It only causes extra reads.

### Privacy, devices, peripherals, brightness

- **A change of the PC's clock can hide a real use of microphone or camera.** Start of the use, start of the process and
  start of the PC are compared as wall-clock times, so after the clock was set forward a use from before looks
  older than the last boot and is not shown. `win/providers/privacy.rs:175-177, 239-241`. The indicator then says
  that nothing is in use.
- **A Bluetooth device that Windows lists late is never reported as connected**, yet its removal is: more than 2 seconds
  after the start it is only remembered. `win/providers/devices.rs:39, 289-293`. One that drops and returns while the
  list is being made ends up as gone (`win/providers/devices.rs:335-360`). A headset with a classic and a low-energy
  half is listed twice under Peripherals (`win/providers/peripherals.rs:68-88`).
- **Sticks plugged in or pulled within the first seconds.** One that arrives during the 2 seconds of Bluetooth listing
  counts as having been there and is not announced (`win/providers/devices.rs:252-254`). One that is pulled in that
  time leaves a passing "Drive E:" (`win/providers/devices.rs:277-286`). The drives on Home wait for the Bluetooth
  listing.
- **A stick whose volume takes more than 6 seconds is announced twice**, first as a USB device, then as a drive.
  `win/providers/devices.rs:37, 116-125, 139-149`. Accepted.
- **Switching the Brightness module off, or quitting, within a tenth of a second of moving a slider can lose the last
  level.** `win/providers/brightness.rs:211-216`.
- **With several monitors one can wait behind another**, since the next set is taken in no order.
  `win/providers/brightness.rs:74-80`.
- **A battery whose level Windows does not know reports nothing**, not even the charger. `win/providers/power.rs:60-69`.
- **After a stop a few questions still go out** to a mouse (its product name) and to USB devices at start
  (`win/providers/peripherals.rs:270`, `win/providers/devices.rs:234-236`). The test for it depends on timing. The
  second reading of the drives has no test.
- **Not said.** A missing consent key is looked for once a minute and never logged (`win/providers/privacy.rs:78-83`).

### System load

- **On a PC without NVIDIA's library, load and name can belong to two different graphics cards**, when none has work.
  `win/providers/stats.rs:364-372`. The entry of a card that was taken out can also win, if it had more memory
  (`win/providers/stats.rs:337-351`). A driver with only the older memory value was never at hand to test.
- **While NVIDIA's library refuses to answer, it is started anew every second.** `win/providers/stats.rs:140-150`.
  Costs processor time while the load is on screen. Cure: wait longer after each failure.
- **A failed reading of the processor times counts as 0%**, and the next one as the average since the PC started.
  `win/providers/stats.rs:64-79`.

### Clipboard, notifications, window pictures, files

- **A very large copy holds the clipboard for a while.** Text is copied twice before the clipboard is given back, with
  no limit on its size, and a picture of up to 64 megapixels is read, hashed and scaled meanwhile. Other apps cannot
  copy or paste for that time. `win/providers/clipboard.rs:287-303, 344-376`.
- **A program that owns the clipboard and does not answer holds a restore up.** The provider's thread waits inside
  `EmptyClipboard` with the clipboard open, so no app can copy or paste meanwhile, and the thread cannot be stopped
  there. The pill says "Not put back" after two seconds; when the call returns the entry is written after all,
  without a look at the request's age or at whether the module is still on, and restores that queued up run then
  too. `win/providers/clipboard.rs` (`put`). Cure: ask the owner window first with
  `SendMessageTimeoutW(WM_NULL, SMTO_ABORTIFHUNG)`, and answer `ok: false` for requests older than two seconds.
- **A window that hangs inside its own drawing blocks the pictures in App progress** and requests pile up. A check
  before asks whether the window answers, which does not cover this. `win/providers/window_peek.rs:226-243, 269-272`.
- **Icons and names are those of the wrong thing at times.** A Store app gets the name of its frame host
  (`win/providers/window_progress.rs:93-96`); a small icon of a window is preferred to the sharp one of its program
  (`win/util/apps.rs:156-161`); and a window handle that Windows gives to another app at once keeps the old name
  (`win/providers/window_progress.rs:64-68`). Store apps under Privacy have a guessed name and no icon
  (`win/providers/privacy.rs:128-133`).
- **Names and icons once looked up are kept until Isle ends**, one per program. `win/util/apps.rs:32-33`.
- **A Downloads folder on FAT or exFAT is still listed every second**, because those do not keep a folder's time.
  `win/providers/downloads.rs:81-90`.
- **Texts in the clipboard code that are wrong.** The comment that a failure leaves the clipboard as it was does not hold
  once it has been emptied, and the error when another app holds it is whatever Windows failed at last.
  `win/providers/clipboard.rs:487-491`. No test covers stopping, restarting or a busy clipboard.
- **Window picture tests.** None sends a dropped request through the provider and expects "no picture"; one passes
  without a word when it finds no taskbar (`win/providers/window_peek.rs`, `another_process_gets_an_answer`).

### Dark mode and lock keys

- **Lock keys pressed while a window of an app run as administrator is in front are not shown.** Windows does not pass
  the input on. `win/providers/lockkeys.rs:42-49`. The next press elsewhere shows the right state.
- **A dark mode change that fails halfway leaves apps and taskbar in different modes, and apps are not told.**
  `win/providers/theme.rs:113-123`.
- **Minor.** If the state of the lock keys cannot be read at start, the first press shows nothing
  (`win/providers/lockkeys.rs:20-34`). The dark mode change can panic if no thread can be started
  (`win/providers/theme.rs:125`). Both registry keys share one event and are armed again at every change of either
  (`win/providers/theme.rs:82-84, 96-99`). Two window messages have the same number, `WM_APP + 1`, on different
  windows (`win/util/msg_thread.rs:17`, `win/provider.rs:11`).

### Fixes without a test

- **A run of the tests can fail falsely on the log level.** The level is one for the whole process; the log file's
  tests share a lock while they depend on it, and the test in `win/util/msg_thread.rs` that sets it to `warn` does
  not take that lock. It can only make a test fail, never pass. Cure: one lock for all three.
- The state the sound provider sends after every command (so a click that changed nothing cannot leave a stale
  icon): `win/providers/audio.rs`, `last = None`. The picture presented again when only the opacity changed:
  `win/shell/mod.rs`. The clipboard's plain no-answer case has a test only together with a settings change.
- No test covers: a name taken by something unreadable when a settings file is set aside (`core/config.rs:211-216`); a
  malformed version resource (`win/util/apps.rs:79-82`); the picture limit of the clipboard; reading media titles only
  when they changed; the second raise after a change of window; the consent prompt after a stop; and forgetting window
  pictures after 3 seconds. The test for the cache of small pictures was never seen failing for the right reason
  (`core/shell/tests.rs:865`).

## Command line

- **`isle` panics when nobody reads its error output any more**, for example `isle nonsense 2>&1 | more` closed early.
  Exit code 101 and a Rust message. `win/bin/isle.rs:92-108`, `win/cli/mod.rs:37, 149`, `win/cli/run.rs:39, 59`.
  Normal output is safe. Cure: write errors as `print` writes output.
- **`isle pipe` stops at a write of zero bytes** by the program before it, as if the input had ended, and cuts off the
  rest. `win/cli/pipe.rs:50-51`. Ruled out: Windows gives the same answer for a closed pipe.
- **A pipe stopped with Ctrl+C can end as done** if the input ends before the signal is noted.
  `win/cli/pipe.rs:21-23`.
- **`isle ask` waits 30 seconds for an island that has gone, and no longer.** That is enough for an update and
  not for a restart by hand that takes its time: then the command ends with code 3 while its question comes back
  on the island, where a click reaches nobody. The 30 seconds cannot be set. `win/cli/question.rs` (`AWAY_MAX`).
- **A click in the last quarter of a second before Isle quits is lost.** The label waits in memory for whoever
  asked, and is not in `activities.json`; the question is not there any longer either, so whoever asked finds
  `no such activity`, as after a dismissal. `core/modules/activities.rs` (`answers`).
- **A waiting `isle ask` still costs 0.3% of one processor core**, against 0.05% for the same pill with nobody
  asking (measured on a test island over 30 seconds; 0.47% before a look for the answer stopped redrawing the
  island). What is left is four requests a second. Way on: hold the request open until the click.
  `win/cli/question.rs` (`POLL`).
- **A label outside ASCII comes back changed in Windows PowerShell 5.1.** `isle ask` prints UTF-8, and that shell
  reads a program's output in the console's code page: seen with code page 437, where `Löschen` came back eight
  characters long. The guide gives two ways round it.
- **`isle debug key` holds no modifier**, and neither does the `key:` step of a test script
  (`win/host/debug.rs:85`, `win/shell/harness.rs:224`). Shift+Tab cannot be played on a test island, nor a
  combination with Ctrl, Alt or Win for a row of the Shortcuts page.
- **One test runs a `.vbs` file through whatever is registered for it.** On a PC where that is an editor, the test opens
  the editor and hangs. `crates/isle-win/tests/cli.rs:609-617`.

## Documentation and repository

- **The test that compares the guide's error table with the island leaves out the timers**: `too many timers` and
  `clear`. Both are in the code now. `crates/isle-win/tests/cli.rs:1184-1187`.
- **The module guide does not mention the shared state file** (`core/modules/state.rs`), so the next module that keeps
  something may write its own and lose the handling of unreadable files. `docs/MODULES.md`.
- **A sentence is slightly off.** README says that finished timers count until they are cleared; they also go when a
  later timer ends (`README.md`, table of modules).
- **The README in the download needs the internet for its pictures and guides.** Its links lead to the same
  version on GitHub, because the download holds neither. `tools/pack-release.ps1`.
- **Unsafe blocks mostly have no note on why they are sound** (for example `win/providers/stats.rs`,
  `win/providers/privacy.rs`).

## Not tried on a real PC

These were tested only in the simulator, by unit tests or not at all. The test islands have no tray icon,
no hotkeys and never take the keyboard, so none of this could be seen there.

- A real click on the pill, Escape, wheel and hover, and the keyboard handed to the island and back to the app before.
  (One real click on a button of a question was made on 0.3.0, and `isle ask` printed its label. Hover, a
  right-click and the drag with Ctrl+Alt were done by hand on 0.3.2 before its release; Escape, the wheel and the
  keyboard were not.)
- The Claude Code plugin with a person at the prompt of Claude Code's own terminal. It was run with `claude -p`
  and as a host that is asked for permissions over the SDK's stream (Claude Code 2.1.358), and installed from
  GitHub.
- Installing with Scoop. `bucket/isle.json` was checked against Scoop's schema, against the way Scoop finds the
  checksum in `SHA256SUMS.txt` and against the release it names; Scoop itself was not run. Scoop starts Isle
  through its `current` folder, a junction: an island started through a junction saw the junction's path as its
  own, so "Start with Windows" should hold across `scoop update`.
- A real update of Isle while a script and a question wait. A test island was quit and started again by hand, with
  an activity, an `isle ask` and a request of the plugin on it, and all three went on.
- Tab, Shift+Tab, Enter, Space and the arrows from a real keyboard, in a view that has it after a click or a hotkey.
  A test island was handed Tab, Left, Enter, Space and Escape with `isle debug key` and did what they ask; Shift
  cannot be held that way.
- The pill staying above the taskbar after a click on the taskbar; Explorer restarting; a taskbar that hides itself.
- Hotkeys pressed in another app; binding from Settings opened by the tray menu; pressing a combination that is already
  bound into a waiting row; holding a combination for a second after binding it to "Open or close the island".
- The tray icon at sign-in, its menu, a double click, and the switch for recordings and streams; a real stream that
  shows the menu while the island is kept out of it.
- Files dragged in and out: the source file still there afterwards, Escape, the next click, a drag out that passes back
  over the island, the drop position on a second monitor.
- Music with real sound: the order in which players other than Spotify report a new track, the player with a real
  browser, and a restart of the Windows process behind media sessions. (Spotify played for about 26 hours on 0.3.1.)
- The default output changing during playback, and the island's own session staying out of the list of apps.
- Two different default microphones, one that will not open, and which one a call uses; the privacy indicator with a
  real call.
- A click on a clipboard entry with a real copy behind it (a test island does not put entries back), and the answer
  when another program holds the clipboard at that moment.
- The opacity setting over a game or a video, by eye.
- The brightness of a real monitor, also whether it answers within the half second in which a change counts as Isle's
  own.
- USB devices and sticks plugged in, pulled and ejected; Bluetooth devices; notices right after login.
- The battery of a wireless mouse while it is awake; battery notices on a laptop.
- Notifications: the consent prompt, everything after "allowed", and the settings page that the tile opens. The
  request for the prompt is made from the provider's own thread (`win/providers/notifications.rs`, `RequestAccess`),
  where Microsoft's guide says "must be called from UI thread"; whether the prompt comes up from there is open,
  and so is whether Windows shows one at all for a program without a package. If it does not, "Allow in Windows"
  does nothing and the way in is Windows Settings.
- A download in Chrome and in Firefox, also cancelled and replaced; yt-dlp; an Explorer copy; a real app with a percentage
  in its title. Icons of other apps on dark glass (dark fringes).
- Network changes while Isle runs, and the graphics load under real load.
- A screenshot from quick actions: Home may still be in the picture. Turning the display off: whether one second is
  enough for the hand to leave the mouse.
- A change of the display mode or scale, as when a stream starts, and the island on a virtual display.
- The PC sleeping with a timer running.
- A real sign-out or shutdown right after a setting was changed.
- A second monitor.
- PowerShell 7.3 quoting, Git Bash, scheduled tasks and SSH, as the guide describes them. A coding agent's hook file.
- A question answered by a person: whether the list that opens by itself is noticed in the middle of other work,
  whether 8 seconds are enough to get to it, and a real click on a button. On a test island the buttons were
  clicked with `isle debug click` only. `isle ask` as a coding agent's permission hook.
- Downloads or shelf on a network share that is away; the block in Task Manager's Startup page.
