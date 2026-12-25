# Security

Isle runs with the rights of the account that starts it and asks for no others. It is one program with no service, no
driver and no update check, and it has no code that talks to the internet.

## The pipe

The `isle` command and scripts reach the island through a named pipe, `\\.\pipe\isle-<session id>`.

- It is open to programs of the same Windows account and to Windows itself (SYSTEM). Other accounts and other
  computers are refused. There is no password: any program that runs under your account can use it.
- Such a program can post, list and clear activities, start, list and cancel timers, open and close Home and Settings,
  read and change every setting (also switch modules on and off, and "Keep out of recordings and streams"), ask what
  kind of thing is on the island, and quit it.
- It can put up to three buttons with texts of its own on an activity and learn which one you clicked. The island
  does nothing else with the click: what follows from it is up to that program. Nothing on the island says which
  program asks, and any program of your account can change a question that is up or collect its answer.
  The plugin for Claude Code in `integrations/claude-code` is such a program: it hands your click to Claude Code as
  the answer to a permission request. Its README says what that means for you.
- It can also have the island save a picture of itself as a PNG in any place your account may write to; a file that is
  there is replaced. The picture shows what the island shows. With Home open that can include the start of what
  you copied last, or the name of what is playing.
- No request runs a program, opens a file or an address, puts something on the clipboard, or changes the volume or
  "Start with Windows".
- A request may be 1 MB long, 64 programs are served at a time, and what cannot be read is answered with an error.
- Requests that act as mouse and keyboard on the island work only in an island started for testing, with
  `ISLE_PROFILE` set.

## What is kept on disk

| File | What is in it |
|---|---|
| `%APPDATA%\Isle\config.json` | Settings and shortcuts |
| `%LOCALAPPDATA%\Isle\timers.json` | Timers and the stopwatch, with their labels |
| `%LOCALAPPDATA%\Isle\shelf.json` | The paths of the files on the shelf, not the files |
| `%LOCALAPPDATA%\Isle\privacy-ignored.json` | Apps you told Privacy to ignore: name, path or package, and for what |
| `%LOCALAPPDATA%\Isle\progress-muted.json` | Names of apps you marked as "Not progress" |
| `%LOCALAPPDATA%\Isle\activities.json` | The live activities that run, as scripts posted them: ids, titles, texts and the labels of buttons. Each leaves the file when it ends |
| `%LOCALAPPDATA%\Isle\isle.log`, `isle.log.1` | The log, up to about 1 MB each |

A settings or state file that cannot be read is kept beside the new one as `.bad`. Nothing is encrypted. "Start with
Windows" is a value named `Isle` under your account's `Run` key in the registry.

Never written to disk by Isle itself: the clipboard history, notifications, what is playing, the messages and
endings of live activities, the answers you click, and the
pictures of windows in App progress. They are in memory only. (A picture of the island, asked for over the pipe, shows
what is on it.) Copies that a program marks as private are not taken into the history.

## What the log holds

Lines from Isle's own code only; what the libraries in it report is left out. They tell of starts and stops, the parts
of Isle that were started or failed, and errors. In these lines can be: the paths of Isle's own files (which contain
your Windows user name), ids of media players and sound devices, names of monitors, drive letters, shortcuts that could
not be set, a setting that could not be read, and the name Windows gives for what kept a drive from being ejected. A
crash is logged with its place in the code and without its message, because the message could quote what was on the
island.

At this level the log does not hold the text of your clipboard or notifications, and a file or address that could not be
opened is named by its kind and length only.

The environment variable `ISLE_LOG` makes the log say more, and then it can hold private text. With `debug` or `trace`
it names each request on the pipe and repeats error answers, which can quote a part of the request. It also holds the
ids of paired and connected devices, Bluetooth addresses included. If `isle-app` is started with `--headless` as well, a
mode for testing, almost everything the island is told is in it too: titles of windows, downloads and music, names of
networks, apps and devices, and paths of files that are opened. The text of copies and notifications is not. Switch it
off again when you are done, and read a log before you attach it to a report.

## Reporting a problem

Report a weakness privately: on <https://github.com/Don-Keyman/isle>, open the Security tab and choose "Report a
vulnerability". Anything that is no danger to others can go to the
[issues](https://github.com/Don-Keyman/isle/issues). Say which version you use (Settings, About) and how to see the
problem.
