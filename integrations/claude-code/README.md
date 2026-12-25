# Claude Code on the island

A plugin for [Claude Code](https://claude.com/claude-code) that shows on the island what Claude Code is doing,
and lets you answer its permission requests with a click.

| In Claude Code | On the island |
|---|---|
| You send a prompt | An activity starts: `Claude Code` over the name of the folder, with a lit piece that travels round the edge. |
| It asks for permission | The activity says `waiting for your answer` and its edge goes dark. If the island can show the whole request, the list opens with a question: `Allow Bash in <folder>?`, the command under it, and the buttons **Allow** and **Deny**. |
| You answer, there or here | The question goes and the activity travels again. |
| The turn ends | A banner: `<folder>: finished`. It says `stopped by an error` or `interrupted` when that is how it ended. |

Each session has an activity of its own, so two sessions show as two.

## What you need

- Isle 0.3.1 or newer, running. (With 0.3.0 the activity and the messages show, and requests come without
  buttons.)
- Claude Code 2.1.335 or newer on Windows. Not in WSL: the hook is a Windows PowerShell script.

Nothing else. The script uses Windows PowerShell 5.1, which every Windows has, and talks to the island's pipe
itself. It does not need `isle.exe` on your `PATH`.

## Install

```
claude plugin marketplace add Don-Keyman/isle
claude plugin install isle@isle
```

Start a new Claude Code session afterwards. To remove it again:

```
claude plugin uninstall isle@isle
claude plugin marketplace remove isle
```

To try it for one session without installing anything, download this folder and name it:
`claude --plugin-dir <path to this folder>`.

### Without the plugin

Copy `hooks/isle-hook.ps1` to a place of your choice and name it in `%USERPROFILE%\.claude\settings.json`. Every
event gets the same command. Only `PermissionRequest` needs the long timeout, in seconds:

```json
{
  "hooks": {
    "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": "powershell.exe", "args": ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "C:\\Tools\\isle-hook.ps1"] }] }],
    "PermissionRequest": [{ "hooks": [{ "type": "command", "command": "powershell.exe", "args": ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "C:\\Tools\\isle-hook.ps1"], "timeout": 3660 }] }],
    "Stop": [{ "hooks": [{ "type": "command", "command": "powershell.exe", "args": ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "C:\\Tools\\isle-hook.ps1"] }] }],
    "StopFailure": [{ "hooks": [{ "type": "command", "command": "powershell.exe", "args": ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "C:\\Tools\\isle-hook.ps1"] }] }],
    "Interrupt": [{ "hooks": [{ "type": "command", "command": "powershell.exe", "args": ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "C:\\Tools\\isle-hook.ps1"] }] }],
    "SessionEnd": [{ "hooks": [{ "type": "command", "command": "powershell.exe", "args": ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "C:\\Tools\\isle-hook.ps1"] }] }]
  }
}
```

`-ExecutionPolicy Bypass` lets this one script run on a PC where Windows PowerShell runs no scripts, which is how
Windows comes. It changes no setting of yours.

## Permission requests

**Claude Code's own prompt stays.** The question on the island is a second place to answer, not the only one.
Whichever answer comes first counts, and the other prompt goes: click Allow here and Claude Code's prompt
closes; answer in Claude Code, in its desktop app or on a phone that follows the session, and the question
leaves the island with the note `Answered in Claude Code`.

**Allow allows this one request.** It adds no rule: the same command asks again next time. Use Claude Code's
own prompt for "always allow". **Deny** tells Claude that you denied the request, and Claude goes on from
there.

**Buttons only under a request that you can read whole.** The island shows one line under the title. A request
gets Allow and Deny only if

- it comes from a tool whose request is a plain yes or no: `Bash`, `PowerShell`, `Edit`, `Write`,
  `MultiEdit`, `NotebookEdit`, `Read`, `Glob`, `Grep`, `WebFetch`, `WebSearch`, or a tool of an MCP server;
- what it asks for is one line of at most 48 characters;
- every one of them is a letter, a digit or a sign of the English keyboard. Any other character could be one
  that is not seen, or one that turns text around, so a command with `é` in it gets no buttons either;
- nothing comes with a command that is not shown: one that is to run in the background or outside the sandbox
  gets no buttons;
- and the island shows all of it. How much fits on a line depends on the letters, and only the island can
  measure that. Under a title or a text that it has to cut, it puts `Cut short here: answer it where it was
  asked.` in the place of the buttons.

What is shown is the request itself: the command, the path of the file (from the folder, if the file is in
it), the address or the search, and for an MCP tool all of its arguments as JSON. It is never the description
that Claude writes beside a command. The title names the tool and the folder; a folder with other characters
in its name is left out of it.

A request that fails one of the first four gets no question: the message `Claude Code needs you` shows for 8
seconds, the activity keeps saying `waiting for your answer`, and you answer in Claude Code.

For an edit the island names the file and not the change. If you want to see the change before you allow it,
answer in Claude Code.

**A question waits for an hour.** After that it is taken down with the note `No answer`, and the activity keeps
saying that Claude Code waits. The cross in the list puts a question away at any time: Claude Code's prompt
still waits for you.

**Across a restart of Isle.** If Isle restarts while a request waits, as it does for an update, the question is
back on the island that starts next, and your click there counts as before. The plugin waits 30 seconds for
that. If Isle stays away for longer, the answer is given in Claude Code.

## What a program on your PC could do

Any program that runs under your Windows account can talk to the island's pipe, as
[SECURITY.md](../../SECURITY.md) says. With this plugin that reaches further than the island: while Isle is
not running, such a program could open a pipe under the island's name and answer "Allow" to every request.
A program that can do this can also write to Claude Code's settings and allow itself everything there, so the
plugin opens no door that was shut. If programs you do not trust run under your account, do not use it.

## Settings

Three numbers at the top of `hooks/isle-hook.ps1`:

| Name | Default | What it is |
|---|---|---|
| `$waits` | 3600 | How long a request waits on the island, in seconds. Keep the `timeout` of `PermissionRequest` in `hooks/hooks.json` a minute above it: that is when Claude Code stops the hook. |
| `$fits` | 48 | The longest request that is asked on the island, in characters. The island still shows no buttons under one that it has to cut. |
| `$away` | 30000 | How long a waiting request gives Isle to start again, in milliseconds. |

The plugin's own copy of the script is replaced when the plugin updates. To keep changes, use the script
without the plugin.

## How it works, and what it leans on

Claude Code runs the script once for every event and hands it the event as JSON. The script sends the island
what [docs/LIVE-ACTIVITIES.md](../../docs/LIVE-ACTIVITIES.md) describes under "Talking to the pipe": `start`,
`update`, `end`, `notify`, and for a question `answer`, four times a second, until you click. For a permission
request it prints its decision in the form Claude Code's hooks reference gives for `PermissionRequest`.

If Isle is not running, or anything goes wrong, the script prints nothing and exits with 0. Claude Code then
behaves as it does without the plugin. A run takes about a quarter of a second: when you send a prompt, when a turn
ends and when a permission is asked for. Nothing runs for the tools Claude uses in
between.

One thing is not in Claude Code's documentation. To learn that you answered in Claude Code, the script reads
the session's file (the `transcript_path` that every event names) and looks for the line that Claude Code writes
when a call starts. If a later version writes that differently, nothing breaks: a question you answered
elsewhere then stays on the island until the turn ends, and a click on it does nothing.

## If nothing shows

- Is Isle running? `isle ping` answers `ok`.
- Is the plugin on? `claude plugin list` names `isle@isle`.
- Did the session start after the install? Hooks are read when a session starts.
- `claude --debug hooks` shows each run of the script and what it printed.

## Tested

With Claude Code 2.1.358 and Isle 0.3.1 on Windows 11, in print mode (`claude -p`) and with a program in the
place of an app that runs Claude Code and is asked for its permissions (the SDK's stream): Allow and Deny on the
island, an answer from that program first, and the turn from prompt to end. With the script alone, given the
events as Claude Code writes them: a restart of Isle while a request waits, and a request that the island has
to cut. Installed from GitHub into an empty configuration. Not tried with a person at the prompt of Claude
Code's own terminal.
