# Shows Claude Code on the Isle island. Claude Code runs this script as a hook and hands it
# one event as JSON on standard input:
#
#   UserPromptSubmit     an activity starts: "Claude Code" over the name of the folder
#   PermissionRequest    the activity says that Claude Code waits for you, and a question with
#                        Allow and Deny goes up if all of the request can be read on the island.
#                        The click goes back to Claude Code. Its own prompt stays open beside
#                        the question: answer either.
#   Stop, StopFailure, Interrupt, SessionEnd
#                        the activity ends: done, failed or cancelled
#
# It talks to the island's pipe as docs/LIVE-ACTIVITIES.md describes it, and needs nothing but
# Windows PowerShell 5.1, which every Windows has. Without a running island, and after any
# error, it prints nothing and exits with 0: Claude Code then goes on as it does without it.
#
# Keep this file in ASCII: Windows PowerShell reads a script without a byte order mark in the
# code page of the PC.

$ErrorActionPreference = 'Stop'
# How long a request waits on the island, in seconds. Claude Code stops the hook a minute
# after that (hooks.json), so keep the two together.
$waits = 3600
# The longest request that is asked on the island, in characters: about what it shows of one
# line. How much that really is depends on the letters, and the island has the last word.
$fits = 48
# How long a request that waits gives an island that has gone to start again, in milliseconds.
# An update of Isle takes a few seconds.
$away = 30000
# The tools whose requests are a plain yes or no. Any other tool wants more than that from
# you (a choice, a plan to read), so it gets no buttons.
$plain = '^(Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit|Read|Glob|Grep|WebFetch|WebSearch|mcp__.+)$'

try {
    $utf8 = New-Object Text.UTF8Encoding($false)
    # (not [Console]::In, which reads in the console's code page)
    $hook = (New-Object IO.StreamReader([Console]::OpenStandardInput(), $utf8)).ReadToEnd() | ConvertFrom-Json
    # Where the session's file ends now. What Claude Code writes after this is news.
    $log = [string]$hook.transcript_path
    $read = -1
    if ($log -and (Test-Path -LiteralPath $log)) { $read = (Get-Item -LiteralPath $log).Length }

    # The island of this Windows session, or the pipe that ISLE_PIPE names (for tests).
    $name = "isle-$([Diagnostics.Process]::GetCurrentProcess().SessionId)"
    if ($env:ISLE_PIPE) { $name = $env:ISLE_PIPE -replace '^\\\\\.\\pipe\\', '' }
    # Connects to it, or throws when none is there within so many milliseconds.
    # (In short tries: while there is no pipe, Connect spins instead of waiting.)
    function Join([int]$patience) {
        $tried = [Diagnostics.Stopwatch]::StartNew()
        while ($true) {
            $pipe = New-Object IO.Pipes.NamedPipeClientStream('.', $name, [IO.Pipes.PipeDirection]::InOut)
            try { $pipe.Connect(100); break } catch {
                $pipe.Dispose()
                if ($tried.ElapsedMilliseconds -ge $patience) { throw }
                Start-Sleep -Milliseconds 200
            }
        }
        $script:reader = New-Object IO.StreamReader($pipe, $utf8)
        $script:writer = New-Object IO.StreamWriter($pipe, $utf8)
        $script:writer.AutoFlush = $true
    }
    Join 300 # throws when Isle is not running, and then there is nothing to do

    # One request to the island's activities, and its answer.
    function Tell([string]$cmd, [hashtable]$with, [int]$patience = $away) {
        $line = @{ target = 'activities'; cmd = $cmd; args = $with } | ConvertTo-Json -Compress -Depth 4
        $back = $null
        try {
            $script:writer.WriteLine($line)
            $back = $script:reader.ReadLine()
        } catch { }
        if ($null -eq $back) {
            # The island has gone. One that starts in its place, as after an update, shows what ran
            # before, so it is asked the same.
            Join $patience
            $script:writer.WriteLine($line)
            $back = $script:reader.ReadLine()
        }
        $back | ConvertFrom-Json
    }

    $session = [string]$hook.session_id -replace '[^0-9A-Za-z]', ''
    $id = 'claude-' + $session.Substring(0, [Math]::Min(12, $session.Length))
    $cwd = [string]$hook.cwd
    $folder = if ($cwd) { Split-Path -Leaf $cwd } else { 'Claude Code' }

    # The turn is over: what this session still asks goes, and its activity ends.
    function Over([string]$result, [string]$message) {
        foreach ($item in (Tell 'list' @{}).data.activities) {
            if ($item.id -like "$id-ask-*") { $null = Tell 'end' @{ id = $item.id; result = 'cancel'; message = 'Answered in Claude Code' } }
        }
        $null = Tell 'end' @{ id = $id; result = $result; message = "$folder`: $message" }
    }

    switch ([string]$hook.hook_event_name) {
        'UserPromptSubmit' {
            $null = Tell 'start' @{ id = $id; title = 'Claude Code'; subtitle = $folder; indeterminate = $true; icon = 'terminal' }
        }
        'PermissionRequest' {
            $tool = [string]$hook.tool_name
            $in = $hook.tool_input
            # What is asked for, in the tool's own words. Never the description that comes with a
            # command: Claude writes that, and it is the command that runs.
            $bare = $true
            $what = switch -Regex ($tool) {
                '^(Bash|PowerShell)$' {
                    # What else comes with a command changes how it runs (in the background, outside
                    # the sandbox) and is not shown: with any of it the request is not all there.
                    $bare = -not ($in.PSObject.Properties | Where-Object { $_.Name -notin 'command', 'description', 'timeout' -and $_.Value })
                    [string]$in.command
                    break
                }
                '^(Edit|Write|MultiEdit|Read|NotebookEdit)$' {
                    # a file in the folder is named from there
                    $path = ([string]$in.file_path + [string]$in.notebook_path) -replace '/', '\'
                    $from = ($cwd -replace '/', '\').TrimEnd('\') + '\'
                    if ($path.StartsWith($from, [StringComparison]::OrdinalIgnoreCase)) { $path.Substring($from.Length) } else { $path }
                    break
                }
                '^WebFetch$' { [string]$in.url; break }
                '^WebSearch$' { [string]$in.query; break }
                # (as deep as it goes: below the depth named here, PowerShell writes a name for what is there)
                default { $in | ConvertTo-Json -Compress -Depth 20 }
            }
            $shown = $tool -replace '^mcp__', '' -replace '__', ': '
            $null = Tell 'start' @{ id = $id; title = 'Claude Code'; subtitle = "$folder`: waiting for your answer"; indeterminate = $false; icon = 'terminal' }
            # Buttons only under a request that can be read whole: nothing comes with it that is not
            # shown, and it is one short line of letters, digits and signs that every keyboard has.
            # Any other character may be one that is not seen, or one that turns the text around.
            $seen = '^[\x20-\x7E]+\z'
            $whole = $bare -and $tool -match $plain -and $shown -match $seen -and $what -and $what.Length -le $fits -and $what -match $seen
            $ask = $null
            if ($whole) {
                # (a name of its own: two requests at once are two questions, and each click goes to its own)
                $ask = "$id-ask-$PID"
                # (a folder with other characters in its name is not named)
                $place = if ($folder -match $seen) { " in $folder" } else { '' }
                # How wide the letters are, only the island knows. Under a title or a text that it
                # has to cut, it shows no button: that is what buttons_if_whole asks for. An island
                # older than 0.3.1 does not know the name and shows none at all.
                $asked = Tell 'start' @{ id = $ask; title = "Allow $shown$place`?"; subtitle = $what; buttons_if_whole = @('Allow', 'Deny'); icon = 'shield'; priority = 60 }
                if (-not $asked.ok) { $ask = $null }
            } else {
                $null = Tell 'notify' @{ title = 'Claude Code needs you'; body = "$folder`: $shown waits for your answer"; icon = 'terminal'; seconds = 8 }
            }
            $mine = $tool + ' ' + ($in | ConvertTo-Json -Compress -Depth 20)
            $watch = [Diagnostics.Stopwatch]::StartNew()
            $label = $null
            $elsewhere = $false
            while ($true) {
                # The click, if there was one. Or the question is gone (the cross in the list): then
                # what is left to wait for is the answer in Claude Code. Or the turn is over.
                $look = if ($ask) { $ask } else { $id }
                $answer = Tell 'answer' @{ id = $look }
                # (an island that quits this moment, or is busy, says so: the question is still asked)
                if (-not $answer.ok -and [string]$answer.error -notlike 'the island *') {
                    if (-not $ask) { break }
                    $ask = $null
                    continue
                }
                if ($answer.data.answer) { $label = $answer.data.answer; break }
                # Answered in Claude Code itself, or in an app that follows the session: the call
                # starts, and the session's file says so.
                # shortcut: that line is not in Claude Code's documentation; without it the question
                # stays until the turn is over. Use a documented sign once there is one.
                if ($read -ge 0) {
                    try {
                        $file = New-Object IO.FileStream($log, 'Open', 'Read', 'ReadWrite, Delete')
                        try {
                            $null = $file.Seek($read, 'Begin')
                            $news = (New-Object IO.StreamReader($file, $utf8)).ReadToEnd()
                        } finally { $file.Dispose() }
                        $news = $news.Substring(0, $news.LastIndexOf("`n") + 1) # whole lines only
                        $read += $utf8.GetByteCount($news)
                        foreach ($line in $news.Split("`n")) {
                            if ($line.Contains('"call-started"')) {
                                $call = $line | ConvertFrom-Json
                                if ($call.type -eq 'call-started' -and ($call.name + ' ' + ($call.input | ConvertTo-Json -Compress -Depth 20)) -eq $mine) { $elsewhere = $true }
                            }
                        }
                    } catch { $read = -1 }
                }
                if ($elsewhere) { break }
                if ($watch.Elapsed.TotalSeconds -gt $waits) {
                    if ($ask) { $null = Tell 'end' @{ id = $ask; result = 'cancel'; message = 'No answer' } }
                    break
                }
                Start-Sleep -Milliseconds 250
            }
            # The answer first: what follows is for the island, and an island that left must not cost it.
            if ($label -eq 'Allow') {
                '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}'
            } elseif ($label -eq 'Deny') {
                '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":"The user denied this with the Deny button on the Isle island."}}}'
            }
            if ($ask -and $elsewhere) { $null = Tell 'end' @{ id = $ask; result = 'cancel'; message = 'Answered in Claude Code' } 0 }
            if ($label -or $elsewhere) { $null = Tell 'update' @{ id = $id; subtitle = $folder; indeterminate = $true } 0 }
        }
        'Stop' { Over 'ok' 'finished' }
        'StopFailure' { Over 'fail' 'stopped by an error' }
        'Interrupt' { Over 'cancel' 'interrupted' }
        'SessionEnd' { Over 'cancel' 'session closed' }
    }
} catch {
    # Not in Claude Code's way: no island, an island that left, an event this script does not know.
}
exit 0
