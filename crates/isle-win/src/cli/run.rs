//! `isle run`: runs a command and shows it as an activity for as long as it takes.

use super::options::{fields, Options};
use super::report::Report;
use serde_json::{Map, Value};
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use windows::Win32::Foundation::{ERROR_BAD_EXE_FORMAT, STATUS_CONTROL_C_EXIT};
use windows::Win32::System::Environment::GetCommandLineW;

/// Longest title made from a command, in characters.
const MAX_TITLE: usize = 60;

/// The commands inside cmd. It prefers them to files of the same name, and so must we:
/// `isle run -- dir` may not run a `dir.bat` that happens to lie in the current folder.
const BUILTINS: [&str; 43] = [
    "assoc", "break", "call", "cd", "chdir", "cls", "color", "copy", "date", "del", "dir", "echo", "endlocal", "erase",
    "exit", "for", "ftype", "goto", "if", "md", "mkdir", "mklink", "move", "path", "pause", "popd", "prompt", "pushd",
    "rd", "rem", "ren", "rename", "rmdir", "set", "setlocal", "shift", "start", "time", "title", "type", "ver",
    "verify", "vol",
];

pub fn run(args: &[String]) -> Result<i32, String> {
    let options = Options::parse(args, &["title=", "icon=", "id="])?;
    let command = match (options.before_dashes, &options.words[..]) {
        (Some(0), words @ [_, ..]) => words,
        (None | Some(0), []) => return Err("missing argument: the command, after --".into()),
        (_, [word, ..]) => return Err(format!("unexpected argument: {word} (the command goes after --)")),
        (Some(_), []) => unreachable!("words before the dashes are words"),
    };
    if ending(command[0]) == "ps1" {
        // Windows opens it in an editor, so nothing would run and the island would report success.
        let quote = if command[0].contains(' ') { "\"" } else { "" };
        let name = command[0].trim_end_matches(['.', ' ']);
        eprintln!("isle: a PowerShell script needs: isle run -- powershell -File {quote}{name}{quote}");
        return Ok(2);
    }
    let typed = typed_command();
    let mut start = Map::from_iter([
        ("id".to_string(), Value::from(format!("run-{}", std::process::id()))),
        ("title".to_string(), cut(String::from_utf16_lossy(typed).trim_end()).into()),
    ]);
    start.extend(fields(&options)?);

    // The console hands Ctrl+C to the command as well, and that one decides what to do about it.
    let report = Report::start(start);
    match execute(command, typed) {
        Ok(status) => {
            let code = status.code().unwrap_or(1); // always there on Windows
            let (result, message) = outcome(code);
            report.end(result, message);
            Ok(code)
        }
        Err(e) => {
            eprintln!("isle run: cannot start {}: {e}", command[0]);
            report.end("fail", Some("Could not start".into()));
            Ok(127)
        }
    }
}

/// What Windows starts by itself, in the order in which a shell looks for them.
const PROGRAMS: [&str; 4] = ["com", "exe", "bat", "cmd"];

/// Runs the command to its end: a program or batch file, or else something only the shell
/// knows, like `echo` or a script that some program is registered for. No text is ever parsed by a
/// shell a second time, because the user's own shell has already taken off the quotes that made it safe.
fn execute(command: &[&str], typed: &[u16]) -> io::Result<ExitStatus> {
    let (name, args) = (command[0], &command[1..]);
    // The rest of the line untouched, because programs differ in how they read quotes.
    let program = |file: &OsStr| Command::new(file).raw_arg(OsString::from_wide(skip_args(typed, 1))).status();
    // The standard library escapes separate arguments for batch files, or refuses them.
    let batch = |file: &Path| Command::new(file).args(args).status();

    let builtin = BUILTINS.iter().any(|builtin| builtin.eq_ignore_ascii_case(name));
    if Path::new(name).components().count() == 1 && !builtin {
        // Windows' own search begins in the folder of this program and in System32, and would
        // start another program than the shell this was typed in.
        return match find(name) {
            Some(file) if is_batch(&file.to_string_lossy()) => batch(&file),
            Some(file) => program(file.as_os_str()),
            None => shell(typed),
        };
    }
    let failed = if is_batch(name) {
        io::ErrorKind::NotFound.into() // no program, so on to the batch files
    } else {
        match program(name.as_ref()) {
            Ok(status) => return Ok(status),
            Err(e) => e,
        }
    };
    let missing = failed.kind() == io::ErrorKind::NotFound;
    // Something else of that name may be in the way: the Unix script `gradlew` next to
    // `gradlew.bat`, or a folder `build` next to `build.bat`.
    let ending = ending(name);
    let in_the_way = ending.is_empty();
    match find_in(&[PathBuf::new()], name, &PROGRAMS[2..]).filter(|_| !builtin && (missing || in_the_way)) {
        Some(file) => batch(&file),
        None if missing || builtin => shell(typed),
        // A file that is no program itself, such as `report.py`: whatever is registered for it.
        None if failed.raw_os_error() == Some(ERROR_BAD_EXE_FORMAT.0 as i32)
            && !in_the_way
            && !PROGRAMS.contains(&ending.as_str()) =>
        {
            shell(typed)
        }
        None => Err(failed),
    }
}

/// The command through cmd, with its operators as plain text.
fn shell(typed: &[u16]) -> io::Result<ExitStatus> {
    // cmd takes a slash in the command's own name for the start of an option.
    let name = typed.len() - skip_args(typed, 1).len();
    let mut typed = typed.to_vec();
    typed[..name].iter_mut().filter(|c| **c == b'/' as u16).for_each(|c| *c = b'\\' as u16);
    let mut line = OsString::from("\"");
    line.push(OsString::from_wide(&escape(&typed)));
    line.push("\""); // with /s, cmd takes off exactly this outer pair
    Command::new("cmd.exe").args(["/d", "/s", "/c"]).raw_arg(line).status()
}

/// The letters after the last dot of a file name, in lower case. Windows ignores dots and spaces at the end of a name.
fn ending(name: &str) -> String {
    let name = Path::new(name.trim_end_matches(['.', ' ']));
    name.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// Whether Windows would run this file through cmd.
fn is_batch(name: &str) -> bool {
    PROGRAMS[2..].contains(&ending(name).as_str())
}

/// The program or batch file meant by a bare name: folder by folder along PATH, and then in the current folder.
fn find(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::env::split_paths(&path).filter(|folder| !folder.as_os_str().is_empty());
    let folders: Vec<PathBuf> = folders.chain([PathBuf::from(".")]).collect();
    find_in(&folders, name, &PROGRAMS)
}

/// The first file of that name in these folders, as it is if it has one of the endings, or else with each of them.
fn find_in(folders: &[PathBuf], name: &str, endings: &[&str]) -> Option<PathBuf> {
    let names: Vec<String> = match endings.contains(&ending(name).as_str()) {
        true => vec![name.to_string()],
        false => endings.iter().map(|ending| format!("{name}.{ending}")).collect(),
    };
    // Not `is_file`, which says no to the stand-ins that Store apps such as winget have on PATH.
    let is_there = |file: &PathBuf| file.symlink_metadata().is_ok() && !file.is_dir();
    folders.iter().flat_map(|folder| names.iter().map(move |name| folder.join(name))).find(is_there)
}

/// Makes cmd take its operators outside double quotes as plain text.
// shortcut: cmd still replaces %NAME% with the variable, which no escape prevents on a command
// line; run built-ins inside this process if that ever matters.
fn escape(line: &[u16]) -> Vec<u16> {
    let mut quoted = false;
    let mut escaped = Vec::with_capacity(line.len());
    for &c in line {
        quoted ^= c == b'"' as u16;
        if !quoted && b"&|<>^()".iter().any(|&operator| c == operator as u16) {
            escaped.push(b'^' as u16);
        }
        escaped.push(c);
    }
    escaped
}

/// How the activity ends for this exit code.
fn outcome(code: i32) -> (&'static str, Option<String>) {
    match code {
        0 => ("ok", None),
        _ if code == STATUS_CONTROL_C_EXIT.0 => ("cancel", None),
        _ => ("fail", Some(format!("Exit code {code}"))),
    }
}

fn cut(title: &str) -> String {
    match title.char_indices().nth(MAX_TITLE) {
        None => title.to_string(),
        Some(_) => title.chars().take(MAX_TITLE - 1).chain(['…']).collect(),
    }
}

/// Everything after the first `--` on this process's command line, exactly as it was given.
fn typed_command() -> &'static [u16] {
    // An option never takes a bare `--` as its value, so the first one is the separator.
    let up_to_dashes = std::env::args_os().take_while(|arg| arg != "--").count() + 1;
    // The system keeps this text for as long as the process lives.
    let line = unsafe { GetCommandLineW() };
    let line = unsafe { std::slice::from_raw_parts(line.0, line.len()) };
    skip_args(line, up_to_dashes)
}

/// What follows the first `count` arguments of a command line, the program's name included.
fn skip_args(line: &[u16], count: usize) -> &[u16] {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let blank = |c: u16| c == b' ' as u16 || c == b'\t' as u16;
    let mut at = 0;
    for arg in 0..count {
        let (mut quoted, mut backslashes) = (false, 0);
        while let Some(&c) = line.get(at).filter(|c| quoted || !blank(**c)) {
            // An odd number of backslashes makes the quote an ordinary character, except in the program's name.
            if c == QUOTE && (arg == 0 || backslashes % 2 == 0) {
                if arg > 0 && quoted && line.get(at + 1) == Some(&QUOTE) {
                    at += 1; // doubled inside quotes: also an ordinary character
                } else {
                    quoted = !quoted;
                }
            }
            backslashes = if c == BACKSLASH { backslashes + 1 } else { 0 };
            at += 1;
        }
        while line.get(at).is_some_and(|c| blank(*c)) {
            at += 1;
        }
    }
    &line[at..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_become_results() {
        assert_eq!(outcome(0), ("ok", None));
        assert_eq!(outcome(3), ("fail", Some("Exit code 3".into())));
        assert_eq!(outcome(-1), ("fail", Some("Exit code -1".into())));
        assert_eq!(outcome(0xC000013Au32 as i32), ("cancel", None));
    }

    #[test]
    fn long_titles_are_cut_to_sixty_characters() {
        let sixty = "é".repeat(60);
        assert_eq!(cut(&sixty), sixty);
        assert_eq!(cut(&"é".repeat(61)), "é".repeat(59) + "…");
        assert_eq!(cut("cargo build"), "cargo build");
    }

    #[test]
    fn batch_files_are_known_by_name() {
        for name in ["a.bat", r"x\A.CMD", "a.cmd.", "a.cmd ", "a.bat. ."] {
            assert!(is_batch(name), "{name}");
        }
        for name in ["a", "bat", "a.bat.exe", "a.bats", r"a.cmd\b", "é"] {
            assert!(!is_batch(name), "{name}");
        }
    }

    #[test]
    fn operators_are_escaped_outside_quotes() {
        for (line, escaped) in [
            ("echo hi", "echo hi"),
            ("a & b && c | d", "a ^& b ^&^& c ^| d"),
            (r#"a "b & c" & d"#, r#"a "b & c" ^& d"#),
            (r#"a^b "^" (<>)"#, r#"a^^b "^" ^(^<^>^)"#),
            (r#"a "b & c"#, r#"a "b & c"#),
        ] {
            let wide: Vec<u16> = line.encode_utf16().collect();
            assert_eq!(String::from_utf16_lossy(&escape(&wide)), escaped, "{line}");
        }
    }

    #[test]
    fn the_command_is_found_as_it_was_typed() {
        for (line, count, rest) in [
            (r#"isle run -- echo "a  b" & c"#, 3, r#"echo "a  b" & c"#),
            (r#""C:\Program Files\isle.exe"  run  --   dir /b"#, 3, "dir /b"),
            (r#"isle run --title "a -- b" -- x"#, 5, "x"),
            (r#"isle run --title "a \" -- b" -- x"#, 5, "x"),
            (r#"isle run --title "a "" -- b" -- x"#, 5, "x"),
            (r#"isle run --title "a\\" -- x"#, 5, "x"),
            (r#""C:\isle\"run -- x"#, 2, "x"),
            ("isle\trun\t--\tx y ", 3, "x y "),
            ("isle run --", 3, ""),
        ] {
            let wide: Vec<u16> = line.encode_utf16().collect();
            assert_eq!(String::from_utf16_lossy(skip_args(&wide, count)), rest, "{line}");
        }
    }
}
