# Live Activities

A Live Activity is something that takes a while and that you want to keep an eye on: a build, a
copy, a backup. The island shows its icon, title and progress while it runs, and says how it
ended. Any program or script can post one with the `isle` command, or by writing to the island's
pipe directly.

## Commands

`isle help` lists all commands. Options can stand anywhere after the command, as `--name value`
or `--name=value`. Write `--` before text that starts with `--` but is not an option, and the
`--name=value` form for a value that starts with `--`.

Ctrl+C goes to the command that `isle run` started, and how the activity ends depends on that command's
exit code: one that Ctrl+C stopped is shown as cancelled, one that caught it and finished as done or
failed. `isle pipe` ends its activity as cancelled after Ctrl+C, and `isle ask` its question. Closing the
console window ends any of the three as cancelled.
If the `isle` process is killed outright, its activity stays until you dismiss it on the island or
run `isle activity clear`.

Exit codes:

| Code | Meaning |
|---|---|
| 0 | Done. |
| 1 | Isle refused, or did not answer. The reason is printed. |
| 2 | The command was not typed right. Nothing was sent. |
| 3 | Isle is not running. |

Two commands work without Isle and have codes of their own:

- `isle run` returns the exit code of its command, or 127 if that was found and could not be started. It
  returns 2 if you typed it wrong or gave it a PowerShell script.
- `isle pipe` returns 0, also without Isle and when the program that reads its output leaves. It returns 1
  only if passing the text on failed.

`isle ask` keeps to the table and gives code 1 a second meaning: nobody answered the question. Then it prints
nothing at all, where a refusal prints its reason. [Ask a question](#ask-a-question) lists its codes.

`isle run` and `isle pipe` say nothing if Isle refuses their activity. That looks the same as Isle not
running. It happens when the Live activities module is off, the title is empty, the id is longer than 64
characters, or 64 activities are running. To find out why, try the same with `isle activity start`, which
prints the reason.

If Isle is restarted while `isle run` or `isle pipe` is at work, the activity is back when Isle is, with its
clock going on: see [What the island shows](#what-the-island-shows). After a logout it is not; then it
appears again with the next progress, or at the end, and the ending says how long it really took.

### Run a command

```
isle run -- cargo build --release
```

Shows the command for as long as it runs and says whether it succeeded. Input, output and the
exit code are those of the command. If Isle is not running, the command runs all the same.

What follows `--` is found like this:

- **A bare name**, such as `npm` or `python`, is looked up in the folders of `PATH`, one after the other,
  and then in the current folder. In each folder `.com` comes first, then `.exe`, `.bat` and `.cmd`. The first
  one found is started.
- **A name with a path**, such as `.\gradlew`, is taken as it is. If it has no ending, `.exe`, `.bat` and
  `.cmd` are tried.
- **Anything else** goes to `cmd`: its built-in commands such as `echo` and `dir`, even if there is a batch
  file of that name, and files that are not programs, such as `.\report.vbs`, which Windows opens with
  whatever is registered for them.

A program gets the rest of the line exactly as `isle` received it. A batch file gets each argument as you
gave it. One that cannot be passed to a batch file safely, such as text with a line break, is refused. In
what goes to `cmd`, the characters `&`, `|`, `<`, `>`, `^`, `(` and `)` are plain text and not operators, but
`%NAME%` is still replaced by the variable.

To use operators, start a shell yourself: `isle run -- cmd /c "dir | sort"`. PowerShell's own commands
and aliases need PowerShell: `isle run -- powershell -Command "Get-ChildItem -Recurse"`. So does a script:
`isle run -- powershell -File deploy.ps1`. A `.ps1` file by itself is refused, because Windows would open
it in an editor instead of running it.

A command that does not exist gives the shell's own message and exit code 1. If something is found
but cannot be started, or an argument is refused, the exit code is 127.

The title is the command as you typed it, cut at 60 characters. It is on the screen, in `isle activity
list` and in a recording or stream of the screen. If the command holds a password or a token, give it
another title with `--title`.

Options: `--title`, `--icon`, and `--id` (by default `run-` and the process id).

### Show the progress a program prints

```
robocopy Photos Backup /e | isle pipe --title "Copying photos"
```

`isle pipe` passes its input on unchanged. The last percentage on each line becomes the progress.
Percentages with a sign (`+5%`) or with a letter or digit right next to them (`x50%`, `50%20`) are
not taken for progress. A pipe does not carry the first program's exit code, so unless you press
Ctrl+C the activity ends as done when the input ends. If Isle is not running, the text is passed on all the same.

Many programs print progress to the error output; add `2>&1` before the `|` for those.

Windows PowerShell 5.1 changes the text between two programs: it takes it apart into lines and puts it
together again, and it loses every character that is not plain ASCII, such as `é`. With `2>&1` it also
wraps the error output in error messages of its own. Use Command Prompt, or let it do the work:

```
cmd /c "robocopy Photos Backup /e 2>&1 | isle pipe"
```

Options: `--title`, `--icon`, and `--id` (by default `pipe-` and the process id).

### Post progress from a script

```powershell
$photos = @(Get-ChildItem *.jpg)
isle activity start resize "Resizing photos" --icon image
for ($i = 1; $i -le $photos.Count; $i++) {
    # ... work on $photos[$i - 1] here ...
    isle activity update resize --progress (100 * $i / $photos.Count) --subtitle $photos[$i - 1].Name
}
isle activity end resize --message "$($photos.Count) photos resized"
```

The first argument is an id of your choice, up to 64 characters. Later commands use it to say which
activity they mean. Starting an id that is already running updates it: progress, subtitle and running time
stay as they are unless you give new ones. So if a script that was killed left its activity behind, the next
run begins with the old values. Put `isle activity end <id> --cancel` before the `start` to begin afresh; it
fails harmlessly if there is nothing to end.

```
isle activity start backup "Backing up photos" --subtitle "Starting" --progress 0 --icon folder --color mint
isle activity update backup --progress 42 --subtitle "D:\Photos\2026" --eta 90
isle activity end backup --message "1,204 photos saved"
isle activity end backup --fail --message "The drive is full"
isle activity list
isle activity clear
```

- `--progress` is a percentage from 0 to 100. (Over the pipe it is a number from 0 to 1.) Use
  `--indeterminate` when there is no telling.
- `--eta` is the time left in seconds.
- `--color` is `#RRGGBB` or one of `amber`, `mint`, `sky`, `coral` and `violet`.
- `--icon` is the name of one of the island's [icons](#icons). An unknown name gives a default icon,
  without an error.
- `--priority` is a whole number from 0 to 255, and 50 if you do not give one. The highest is shown first.
  For comparison: timers have 60, app progress and downloads 45, media 40, paused timers 35, the shelf 20
  and privacy 10.
- `end` takes `--ok` (the default), `--fail` or `--cancel`.
- `list` prints id, progress and title with tabs between them, and `-` where there is no progress.

Up to 64 activities can run at a time; one more is refused with `too many activities`. Titles, subtitles
and messages are cut at 1,024 characters.

Windows PowerShell 5.1 leaves out an empty argument, so in `--subtitle ""` the next word becomes the
subtitle. Write `--subtitle=`, which also removes a subtitle that is there.

### Show a message

```
isle notify "Backup finished" "1,204 photos saved" --color mint --seconds 6
```

The second text is optional. The message stays for 4 seconds unless `--seconds` says otherwise. More than
60 seconds count as 60.

A coding agent can use this to call you back. Set this command as its notification hook:

```
isle notify "Agent" "Waiting for your answer" --color amber
```

In Claude Code that goes into `settings.json` (the command was tested, this file was not):

```json
{
  "hooks": {
    "Notification": [
      { "hooks": [{ "type": "command", "command": "isle notify \"Agent\" \"Waiting for your answer\" --color amber" }] }
    ]
  }
}
```

### Ask a question

```
isle ask "Agent" "Delete 14 files in the build folder?" --button Allow --button Deny --timeout 5m
```

Shows the question with one button for each `--button` and waits until you click one. Then it prints the label
of that button and returns 0. The second text is optional.

(For Claude Code's permission requests there is a ready-made plugin that asks this way:
[integrations/claude-code](../integrations/claude-code/README.md).)

Give one to three buttons. There are none by default: the label is what your script gets back, so the script
names them. A label has 1 to 20 characters. Three buttons have room for about ten characters each. A longer label
is cut with an ellipsis on the island and still printed whole.

The island opens its list of activities by itself so that you see the question, with its buttons under it. If
Home, Settings or any other view is open, that stays, and nothing opens while a fullscreen app or the lock screen
hides the island. The list closes again when the pointer has left it, or after 8 seconds if the pointer never
came. From then on the question waits like any activity: in the pill, unless something with a higher priority is
there, and a click on it opens the list again. The pill and banners have nothing to click.

A click on a button counts once the question has stood in its place, unchanged, for half a second. So a click that
was on its way to something else is no answer: not when the list has just opened, not when an answer to the
question above has just moved this one up, and not when the text or the buttons have just changed. The list that
opens by itself does not take the keyboard. In a list that you opened yourself, Tab goes to the buttons, and Enter
or Space presses the one that is marked.

A script acts on the answer. In PowerShell:

```powershell
$answer = isle ask "Deploy" "Version 2.4 is built. Publish it?" --button Publish --button "Not now" --timeout 10m
if ($answer -eq "Publish") {
    # ... publish here ...
    isle notify "Deploy" "Version 2.4 is published" --color mint
}
```

And in bash:

```bash
answer=$(isle ask "Deploy" "Version 2.4 is built. Publish it?" --button Publish --button "Not now" --timeout 10m)
if [ "$answer" = "Publish" ]; then
    # ... publish here ...
    isle notify "Deploy" "Version 2.4 is published" --color mint
fi
```

The label is printed in UTF-8. Windows PowerShell 5.1 reads the output of a program in the console's code page,
so there a label with a character outside ASCII, such as `ö`, arrives changed and no longer equals the text in
your script. Keep the labels that a script compares to ASCII, or set
`[Console]::OutputEncoding = [Text.Encoding]::UTF8` before you ask.

When nobody answers, nothing is printed, so `$answer` is empty, and the exit code is not 0:

| Code | Printed | Meaning |
|---|---|---|
| 0 | The label, on standard output | A button was clicked. |
| 1 | Nothing | Nobody answered: the question was dismissed with the cross, cleared or ended, its time ran out, or you pressed Ctrl+C. |
| 1 | The reason, on the error output | Isle refused the question, or stopped answering. |
| 2 | The mistake, on the error output | The command was not typed right. Nothing was sent. |
| 3 | `isle: Isle is not running`, on the error output | Isle is not running. |

`--timeout` is a duration as [`isle timer`](#start-a-timer) takes it, up to 24 hours. When it has passed, the
question is taken down: it ends as cancelled with the message `No answer`. Without `--timeout` the command waits
for as long as the question is there. Ctrl+C and closing the console window take the question down as well. A
click that comes just before any of these still counts: its label is printed and the code is 0.

`isle ask` asks the island for the answer four times a second, so the label is printed within a moment of the
click. If Isle quits while the question is up, the command waits up to 30 seconds for it to start again, as it
does for an update: the question is back on the island that starts next, and a click there is printed like any
other. If Isle stays away for longer, or `--timeout` passes meanwhile, the command ends with code 3, or with code
1 and the reason if Isle is there and does not answer. If the `isle` process is killed outright, the question
stays on the island, and a click on it then reaches nobody.

Options: `--button`, `--timeout`, `--icon`, `--color`, `--priority`, and `--id` (by default `ask-` and the
process id). Two questions that are up at the same time need two ids. Asking under an id that is on the island
already puts the new question in that one's place, with its own title, text and buttons, and the list opens for it
as for any new question. Only one of the two commands gets the answer.

A script that talks to the pipe itself does what `isle ask` does. It starts an activity with `buttons` and then
asks for the `answer` until there is one:

```
{"target":"activities","cmd":"start","args":{"id":"deploy","title":"Deploy","subtitle":"Publish version 2.4?","buttons":["Publish","Not now"]}}
{"ok":true,"data":null}
{"target":"activities","cmd":"answer","args":{"id":"deploy"}}
{"ok":true,"data":{"answer":null}}
{"target":"activities","cmd":"answer","args":{"id":"deploy"}}
{"ok":true,"data":{"answer":"Publish"}}
{"target":"activities","cmd":"answer","args":{"id":"deploy"}}
{"ok":false,"error":"no such activity: deploy","data":null}
```

- Every request is answered at once. None waits for the click: ask again, a few times a second.
- `"answer":null` says that the activity is still running and nobody has clicked. An activity without buttons
  answers the same.
- A click takes the activity off the island at once, with no banner. Its label is kept and given out once, to the
  next `answer` for that id.
- `no such activity: <id>` says that no answer will come. The label was collected already, or the activity was
  dismissed with the cross, ended or cleared, or it never started.
- Up to 64 answers are kept. When another comes, the one that has waited longest is dropped. Starting the id again
  drops the answer kept under it, and so does `clear`. Answers are not saved: they are gone when Isle quits or the
  Live activities module is switched off.
- `update` puts buttons on a running activity, changes them, or takes them away with an empty list. The list of
  activities opens by itself when an activity that had no buttons gets some, and not when its buttons change.
- A `start` under an id that asks already is a new question if its title, its subtitle or its buttons are not the
  ones that are there: the list opens for it. A `start` that names no subtitle keeps the one that is there, so name
  it, empty if need be, as `isle ask` does.
- Whatever changes the title, the subtitle or the buttons of a question, a click counts again only half a second
  later. A script that rewrites the text of its question every second leaves little time to answer it.

[Talking to the pipe](#talking-to-the-pipe) has the arguments and the errors.

### Start a timer

```
isle timer 5m
isle timer 1h30m Laundry is done
```

The duration is a number of seconds (`90`), or hours, minutes and seconds in that order (`1h30m`,
`2m30s`), up to 24 hours. The rest is the label. The command prints the timer's id. There can be 64 timers.

Everything else about timers goes through `isle call`, which sends one request to the island and prints the
answer. Its last argument is JSON, and each shell needs the quotes in it written differently. To pause the
timer with id 1:

| Shell | Command |
|---|---|
| Command Prompt | `isle call timers pause "{\"id\":1}"` |
| Windows PowerShell 5.1 | `isle call timers pause '{\"id\":1}'` |
| PowerShell 7.3 and later | `isle call timers pause '{"id":1}'` |

Without the backslashes, Windows PowerShell 5.1 drops the quotes and the island never sees valid JSON.
`resume` and `cancel` work the same way, and there is a `stopwatch`. Over the pipe a timer can be up to
359,999 seconds long (99:59:59). [Talking to the pipe](#talking-to-the-pipe) has all requests.

### Scheduled tasks, services and SSH

The island belongs to your Windows login session, and `isle` looks for it in the session it runs in itself. A
scheduled task set to "Run whether user is logged on or not", a service and an SSH login have sessions of
their own, so there `isle` says that Isle is not running. There are two ways out:

- Set the scheduled task to "Run only when user is logged on".
- Name the island's pipe in the environment variable `ISLE_PIPE`:
  `set ISLE_PIPE=\\.\pipe\isle-<session id>`. The session id is that of your desktop, printed there by
  `(Get-Process -Id $PID).SessionId` in PowerShell. It can change when you sign in again. The island accepts
  this from programs of the same Windows account.

## What the island shows

**While it runs**, the pill shows the icon, the title and the percentage, or how long it has been
running if there is no percentage. The edge of the pill is lit as far as the progress goes. With
`--indeterminate` a lit piece travels round the edge, and with neither the edge stays dark. A click
opens a list of all activities with their subtitles, running times and, where you gave `--eta`, the time
left.

**A question** has its buttons in that list, in a row under its other lines, and the list opens by itself when
the question arrives. In the pill and in a banner it looks like any activity. A click on a button takes it off
the island at once, and no banner follows. The cross dismisses it like any activity, and then nobody gets an
answer.

**When it ends**, a banner shows for 4 seconds with the title and your message under it:

| Ended as | Mark | Edge | Without a message it says |
|---|---|---|---|
| done | a check on mint | all lit in mint | `Done in 1m 12s` |
| failed | a cross on coral | all lit in coral | `Failed after 1m 12s` |
| cancelled | a dash on grey | dark | `Cancelled after 12s` |

If it took less than a second, only the first word shows. A click puts the banner away. If the list is
open, the ending shows there instead, in the activity's place. If the island is hidden by a fullscreen
app or the lock screen, its time passes unseen.

**Endings and messages are shown one after another**, each for its full time. When more than eight wait,
the oldest waiting successes are left out, and if none of them is a success, the oldest messages and
cancelled ones. A failure never is.

**Nothing times out.** An activity runs until something ends it. If the script or the `isle` process
behind it was killed, it stays on the island until you dismiss it with the cross in the list or run
`isle activity clear`. Dismissing only takes it off the island and does not stop the program.

**What runs comes back when Isle starts again.** Isle keeps the activities that run in
`%LOCALAPPDATA%\Isle\activities.json`: their ids, texts, buttons, progress and times. When it starts again in
the same Windows login, after an update say, they are back as they were, with their clocks going on, and the
script that posted them goes on as if nothing had happened. A question comes back with its buttons; the list
does not open for it a second time. The file follows at once when an activity starts, ends, is dismissed or
answered, or gets other buttons, and within a second when only its progress or a text changes, so what comes
back can be a second behind. After a logout or a restart of Windows nothing comes back: the scripts that would
have ended those activities have ended themselves. Messages, the banners of endings, and answers that nobody
collected are not kept. `isle activity clear` empties the file, and so does switching the Live activities
module off.

## Talking to the pipe

The island listens on the named pipe `\\.\pipe\isle-<session id>`, where the session id is that of
your Windows login session (`(Get-Process -Id $PID).SessionId` in PowerShell). Write one JSON object
per line, in UTF-8, and read one line back for each. A connection can carry any number of requests.

- A line is answered once its newline has arrived, and not before.
- Read the answer before you close. A request whose sender has left by the time the island gets to it is
  dropped if the island was busy for more than a moment.
- With 64 programs connected, the one that has been silent longest is disconnected when another comes. Open
  a new connection when you have something to say again.

```
{"target":"activities","cmd":"start","args":{"id":"build","title":"Building","progress":0.4}}
{"ok":true,"data":null}
{"target":"activities","cmd":"end","args":{"id":"bild"}}
{"ok":false,"error":"no such activity: bild","data":null}
```

Target `activities`:

| cmd | args | answer |
|---|---|---|
| `start` | `id` (string, 1 to 64 characters), `title` (string, not empty); optional `subtitle` (string), `progress` (number 0 to 1), `indeterminate` (bool), `icon` (string), `color` (string), `eta` (number, seconds left), `priority` (integer 0 to 255, default 50), `buttons` (list of one to three strings of 1 to 20 characters), `buttons_if_whole` (a list like `buttons`, in their place) | ok, or error `too many activities` if 64 are running. An existing id is updated instead. |
| `update` | `id`, plus any of the optional fields of `start` and `title` | ok, or error `no such activity: <id>`. Setting `progress` ends `indeterminate`, and the other way round. An empty list of `buttons` takes the buttons away. |
| `end` | `id`; optional `result` (`"ok"`, `"fail"` or `"cancel"`, default `"ok"`), `message` (string) | ok, or error `no such activity: <id>` |
| `answer` | `id` | ok, data `{ "answer" }`: the label of the button that was clicked, given out once, or `null` while the activity runs and nobody has clicked. Error `no such activity: <id>` if nothing runs under that id and no answer is kept for it. |
| `notify` | `title`; optional `body`, `icon`, `color`, `seconds` (number, default 4, more than 60 counts as 60) | ok |
| `list` | none | ok, data `{ "activities": [ { "id", "title", "subtitle", "progress", "indeterminate", "elapsed" } ] }` |
| `clear` | none | ok |

What is wrong with a request is said in the answer:

| Request | Error |
|---|---|
| `start {"title":"Building"}` | `missing id` |
| `start {"id":"  ","title":"Building"}` | `missing id` |
| `start {"id":"build"}` | `missing title` |
| `start {"id":7,"title":"Building"}` | `bad id: not text` |
| `start {"id":"<65 characters>","title":"Building"}` | `bad id: longer than 64 characters` |
| `start {"id":"build","title":7}` | `bad title: not text` |
| `start {"id":"build","title":"Building","subtitle":true}` | `bad subtitle: not text` |
| `start {"id":"build","title":"Building","icon":1}` | `bad icon: not text` |
| `start {"id":"build","title":"Building","color":"red"}` | `bad color: red` |
| `start {"id":"build","title":"Building","progress":42}` | `bad progress: 42` |
| `start {"id":"build","title":"Building","eta":-1}` | `bad eta: -1` |
| `start {"id":"build","title":"Building","indeterminate":"yes"}` | `bad indeterminate: yes` |
| `start {"id":"build","title":"Building","priority":256}` | `bad priority: not a whole number from 0 to 255` |
| `start {"id":"build","title":"Building","buttons":[]}` | `bad buttons: not a list of one to three short texts` |
| `start {"id":"build","title":"Building","buttons":["1","2","3","4"]}` | `bad buttons: not a list of one to three short texts` |
| `start {"id":"build","title":"Building","buttons":["Allow in every folder"]}` | `bad buttons: not a list of one to three short texts` |
| `start {"id":"build","title":"Building","buttons_if_whole":[]}` | `bad buttons_if_whole: not a list of one to three short texts` |
| `update {"id":"bild","progress":0.5}` | `no such activity: bild` |
| `end {"id":"bild"}` | `no such activity: bild` |
| `answer {"id":"bild"}` | `no such activity: bild` |
| `notify {"title":"Hello","body":7}` | `bad body: not text` |
| `notify {"title":"Hello","seconds":-1}` | `bad seconds: -1` |

`end` can also answer `bad result: <value>` and `bad message: not text`. A value or id that is repeated in
an answer is cut at 64 characters. An id or title of nothing but spaces counts as missing. A `progress` of up
to 1.001 is taken as 1, for scripts that add up parts. The error for `buttons` is the same whatever is wrong with
them and repeats no label. A label is counted, shown and given back without the spaces around it.

`buttons_if_whole` is for a question that nobody should answer unread. It is read as `buttons` is and takes
their place, and the island offers these buttons only while it shows the title and the subtitle whole. Where it
has to cut one of them with an ellipsis, `Cut short here: answer it where it was asked.` stands in the place of
the buttons, and no click is taken. How much fits depends on the letters, so only the island can tell: a
subtitle of some 48 small letters, a title of some 40. If a request has both names, `buttons_if_whole` counts.
An island older than 0.3.1 does not know the name and shows the activity without buttons. `isle ask` has no
option for it.

A request that is refused changes nothing. An argument that is `null` counts as not given, and arguments
with other names are ignored. If a request has both `progress` and `"indeterminate": true`, the progress
counts.

Once an activity has ended or was dismissed, `update`, `end` and `answer` answer `no such activity: <id>`. The
id can be started again at once. In the answer to `list`, `elapsed` is in whole seconds, `subtitle` and `progress`
are `null` where there is none, and the highest priority comes first. Buttons are not in it. Endings and
messages are not listed, but `clear` puts them away too, and with them the answers that are kept.
[Ask a question](#ask-a-question) says how `buttons` and `answer` work together.

Colors are `#RRGGBB` or a palette
name (`amber`, `mint`, `sky`, `coral`, `violet`).

Target `timers`:

| cmd | args | answer |
|---|---|---|
| `start` | `seconds` (number above 0, at most 359999); optional `label` (string, cut after 300 characters) | ok, data `{ "id" }`, or error `seconds must be a number above 0`, `seconds must be at most 359999`, `label must be text` or, with 64 timers in the list, `too many timers` |
| `list` | none | ok, data `{ "timers": [ { "id", "label", "seconds", "left", "state" } ], "stopwatch": { "elapsed", "state" } }`. `state` is `running`, `paused` or, for a timer, `done`. `label` and `stopwatch` are `null` where there is none. |
| `pause`, `resume` | `id` (the number that `start` answered with) | ok, also if it is paused or running already, or error `timer <id> is done` |
| `cancel` | `id` | ok. The timer is removed, a finished one too. |
| `clear` | none | ok. The finished timers are removed. |
| `stopwatch` | `action`: `"start"`, `"pause"` or `"reset"` | ok. `start` also resumes a paused stopwatch, and `reset` removes it. Errors: `the stopwatch is not running`, `action must be start, pause or reset` |

`pause`, `resume` and `cancel` can also answer `no such timer: <id>` or `id must be the number that start
answered with`. The stopwatch has no id for them. A finished timer stays in the list until it is dismissed,
restarted, cancelled or cleared, until a later one ends, or until Isle quits.

Target `shell`, the island itself:

| cmd | args | what it does |
|---|---|---|
| `home`, `settings` | none | opens Home or Settings |
| `toggle`, `close` | none | opens or closes the island; closes it |
| `config.get` | `path`, such as `"appearance.scale"` or `"hotkeys.<action id>"` | answers with that setting, or with error `no such setting` |
| `config.set` | `path`, `value` | changes that setting |
| `module.enable` | `id` of a module, `enabled` (bool) | switches the module on or off |

`isle call <target> <cmd> [json]` sends any of these requests and prints the answer, for example
`isle call timers list`. [Start a timer](#start-a-timer) shows how to write the JSON in each shell.

A shortcut is the setting `hotkeys.<action id>`. The id of a module's action begins with the module, as in
`mic.toggle`. In Command Prompt, this sets the shortcut that mutes or unmutes the microphone:

```
isle call shell config.set "{\"path\":\"hotkeys.mic.toggle\",\"value\":\"Ctrl+Alt+M\"}"
```

Any target can answer with these errors:

| error | when |
|---|---|
| `there is no module called <target>` | the target is misspelled |
| `the <target> module is off` | the module is switched off in Settings |
| `unknown command <target>.<cmd>` | the module has no such command |
| `malformed request: <reason>` | the line is not a JSON object with `target` and `cmd` |
| `request is longer than 1 MB` | the line is too long |
| `the <target> module failed and is off until Isle starts again` | the module broke down, which the log says more about |
| `the island did not answer within 5s` | the island is stuck or very busy |
| `the island is quitting` | it was asked to quit before it got to this request |
| `the island dropped the request` | the answer was lost on the way out |

## Icons

`activity`, `alarm-clock`, `arrow-big-up-dash`, `arrow-down-to-line`, `battery`, `battery-charging`,
`battery-full`, `battery-low`, `battery-medium`, `bell`, `bell-off`, `bluetooth`, `calendar`, `camera`,
`check`, `chevron-down`, `chevron-left`, `chevron-right`, `chevron-up`, `circle`, `circle-alert`,
`circle-play`, `clipboard`, `clock`, `coffee`, `copy`, `cpu`, `download`, `ellipsis`, `ethernet-port`,
`eye`, `eye-off`, `file`, `files`, `folder`, `gamepad-2`, `gauge`, `grip-horizontal`, `hammer`,
`hard-drive`, `hash`, `headphones`, `hourglass`, `image`, `info`, `keyboard`, `link`, `loader`, `lock`,
`map-pin`, `memory-stick`, `mic`, `mic-off`, `minus`, `monitor`, `moon`, `mouse`, `music`, `package`,
`pause`, `pin`, `pin-off`, `play`, `plug`, `plus`, `power`, `rotate-ccw`, `search`, `settings`, `shield`,
`skip-back`, `skip-forward`, `sliders-horizontal`, `sparkles`, `speaker`, `square`, `sun`, `terminal`,
`thermometer`, `timer`, `timer-reset`, `trash-2`, `triangle-alert`, `upload`, `usb`, `video`, `volume`,
`volume-1`, `volume-2`, `volume-x`, `wifi`, `wifi-off`, `x`, `zap`.

They are icons of the Lucide set, under the names they have there.

## Testing without the island

To test a script without the island, set the environment variable `ISLE_PIPE` to the full path of
another pipe. The `isle` command then talks to that one. The island itself ignores it.
