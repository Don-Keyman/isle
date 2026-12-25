//! `isle`: the command-line tool. Talks to the running island and runs provider probes.
//! The commands for Live Activities are in `isle_win::cli`, with exit codes of their own.
//!
//! Exit codes: 0 done, 1 the island said no (or the connection broke, or no answer came, or nobody
//! answered the question of `isle ask`), 2 bad usage, 3 Isle is not running.

#[cfg(windows)]
mod cli {
    use isle_core::ipc::{Request, Response};
    use isle_win::cli::{ask, print};
    use isle_win::host::{client_call, connect, profile_dir, profile_problem};
    use serde_json::{json, Value};
    use std::io::{self, BufRead, BufReader, Write};

    const USAGE: &str = "\
usage: isle <command>

  ping                              check that the island is running
  toggle                            open or close the island
  quit                              stop the island
  activity start <id> <title>       show an activity (--progress, --subtitle, --icon, --color, --eta ...)
  activity update <id>              change an activity (the same options, and --title)
  activity end <id>                 finish an activity (--ok, --fail or --cancel, --message)
  activity list                     print the running activities
  activity clear                    remove all activities
  notify <title> [body]             show a short message (--icon, --color, --seconds)
  ask <title> [body]                ask a question, print the button clicked (--button one to three times, --timeout ...)
  run -- <command> [args...]        run a command and show it until it ends (--title, --icon, --id)
  pipe                              pass input on to output and show the progress in it (--title, --icon, --id)
  timer <duration> [label...]       start a timer: 90, 5m, 1h30m
  call <target> <cmd> [json]        send one request and print the response
  help                              print this
  --version                         print the version

For testing (debug works only on test islands, those started with ISLE_PROFILE set):

  debug shot <png>                  save a screen capture of the island
  debug click|rclick|move <x> <y>   synthetic pointer input, in pixels from the monitor's top-left
  debug wheel <x> <y> <dy>          synthetic wheel input, in notches
  debug key <name>                  synthetic key press: Escape, Enter, F5, a ...
  debug fuzz                        send the island garbage and check that it keeps answering
  probe <provider> [seconds] [command-json ...]
                                    run one provider and print what it reports
";

    pub fn run(args: &[String]) -> i32 {
        if let Some(problem) = profile_problem() {
            return fail(2, problem);
        }
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        match words[..] {
            ["probe", ..] => isle_win::probe::run(&args[1..]),
            ["activity" | "notify" | "ask" | "run" | "pipe" | "timer", ..] => isle_win::cli::run(args),
            ["ping"] => done(send("shell", "ping", Value::Null)),
            ["toggle"] => done(send("shell", "toggle", Value::Null)),
            ["quit"] => done(send("shell", "quit", Value::Null)),
            ["call", target, cmd] => call(target, cmd, "null"),
            ["call", target, cmd, args] => call(target, cmd, args),
            ["debug", "shot", path] => match std::path::absolute(path) {
                Ok(path) => done(send("debug", "shot", json!({ "path": path }))),
                Err(e) => fail(2, &format!("{path}: {e}")),
            },
            ["debug", kind @ ("click" | "rclick" | "move"), x, y] => {
                let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>()) else { return usage() };
                let button = if kind == "rclick" { "right" } else { "left" };
                let steps: &[&str] = if kind == "move" { &["move"] } else { &["move", "down", "up"] };
                let sent = steps.iter().try_for_each(|step| {
                    send("debug", "pointer", json!({ "kind": step, "x": x, "y": y, "button": button })).map(drop)
                });
                done(sent)
            }
            ["debug", "wheel", x, y, dy] => {
                let (Ok(x), Ok(y), Ok(dy)) = (x.parse::<f32>(), y.parse::<f32>(), dy.parse::<f32>()) else {
                    return usage();
                };
                done(send("debug", "pointer", json!({ "kind": "wheel", "x": x, "y": y, "dy": dy })))
            }
            ["debug", "key", name] => done(send("debug", "key", json!({ "key": name }))),
            // 300 connections and a 10 MB line are not for the island somebody uses.
            ["debug", "fuzz"] if profile_dir().is_none() => fail(2, "debug fuzz is for test islands (set ISLE_PROFILE)"),
            ["debug", "fuzz"] => fuzz(),
            ["--help" | "-h" | "help"] => {
                print(USAGE.trim_end());
                0
            }
            ["--version" | "-V"] => {
                print(concat!("isle ", env!("CARGO_PKG_VERSION")));
                0
            }
            [] => usage(),
            ["ping" | "toggle" | "quit" | "call" | "debug", ..] => {
                eprintln!("isle: the wrong arguments for {}", words[0]);
                usage()
            }
            [word, ..] => {
                eprintln!("isle: unknown command: {word}");
                usage()
            }
        }
    }

    fn usage() -> i32 {
        eprint!("{USAGE}");
        2
    }

    fn fail(code: i32, message: &str) -> i32 {
        eprintln!("isle: {message}");
        code
    }

    /// One request, one response. Err is the exit code, with the reason already printed.
    /// Other subcommands are built on this.
    fn exchange(target: &str, cmd: &str, args: Value) -> Result<Response, i32> {
        ask(target, cmd, args).map(|(response, _)| response).map_err(|failure| failure.report())
    }

    /// Like `exchange`, but a refusal from the island is an error too.
    fn send(target: &str, cmd: &str, args: Value) -> Result<Response, i32> {
        let response = exchange(target, cmd, args)?;
        if response.ok {
            Ok(response)
        } else {
            Err(fail(1, response.error.as_deref().unwrap_or("the island refused")))
        }
    }

    fn done<T>(result: Result<T, i32>) -> i32 {
        result.map_or_else(
            |code| code,
            |_| {
                print("ok");
                0
            },
        )
    }

    /// `isle call`: prints the response as it came, whatever it says.
    fn call(target: &str, cmd: &str, args: &str) -> i32 {
        let Ok(args) = serde_json::from_str(args) else { return fail(2, "the arguments are not valid JSON") };
        match exchange(target, cmd, args) {
            Ok(response) => {
                print(&serde_json::to_string(&response).unwrap_or_default());
                !response.ok as i32
            }
            Err(code) => code,
        }
    }

    const PING: &[u8] = b"{\"target\":\"shell\",\"cmd\":\"ping\"}\n";

    /// Garbage on the pipe costs one error reply or one dropped client,
    /// never the server.
    fn fuzz() -> i32 {
        if let Err(code) = exchange("shell", "ping", Value::Null) {
            return code;
        }
        let mut failed = 0;
        let mut check = |what: &str, outcome: Result<String, String>| match outcome {
            Ok(detail) => println!("pass  {what}{detail}"),
            Err(why) => {
                println!("FAIL  {what}: {why}");
                failed += 1;
            }
        };

        let megabytes = |n: usize| [vec![b'x'; n << 20], b"\n".to_vec()].concat();
        let garbage: [(&str, Vec<u8>); 6] = [
            ("malformed JSON", b"{ not json\n".to_vec()),
            ("JSON that is not a request", b"[1, 2, 3]\n".to_vec()),
            ("a request without a command", b"{\"target\":\"shell\"}\n".to_vec()),
            ("bytes that are not text", b"\xff\xfe\x00\x01\n".to_vec()),
            ("a 2 MB line", megabytes(2)),
            ("a 10 MB line", megabytes(10)),
        ];
        for (what, bytes) in &garbage {
            check(what, refused_then_served(bytes).map(|error| format!(": {error}")));
        }

        let vanish = |bytes: &[u8]| {
            connect().and_then(|mut pipe| pipe.write_all(bytes)).map(|_| String::new()).map_err(|e| e.to_string())
        };
        check("half a request, then disconnect", vanish(b"{\"target\":\"shell\",\"cm"));
        check("a request, then disconnect without reading the answer", vanish(PING));
        check("connect, then disconnect", vanish(b""));

        let pings: Vec<_> = (0..50).map(|_| std::thread::spawn(ping)).collect();
        let answered = pings.into_iter().filter_map(|ping| ping.join().ok()).filter(Result::is_ok).count();
        check(
            "50 pings at once",
            if answered == 50 { Ok(String::new()) } else { Err(format!("only {answered} answered")) },
        );

        // Silent connections must neither pile up nor lock anybody out: the island has a
        // fixed number of seats, and lets the most silent client go when a newcomer needs one.
        let silent: Vec<_> = (0..300).map_while(|_| connect().ok()).collect();
        let outcome = if silent.len() == 300 { ping() } else { Err(format!("only {} could connect", silent.len())) };
        check("300 connections held open, then a ping", outcome);
        drop(silent);

        check("ping afterwards", ping());

        if failed == 0 {
            println!("fuzz: the island survived all of it");
        }
        (failed > 0) as i32
    }

    /// Ok if the island answers a ping on a new connection.
    fn ping() -> Result<String, String> {
        match client_call(&Request::new("shell", "ping", Value::Null)) {
            Ok(response) if response.ok => Ok(String::new()),
            Ok(response) => Err(response.error.unwrap_or_default()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Sends one bad line and expects an error reply, then expects the same connection to
    /// answer a ping. Ok carries the error text the island gave.
    fn refused_then_served(bytes: &[u8]) -> Result<String, String> {
        let attempt = || -> io::Result<(Response, Response)> {
            let pipe = connect()?;
            let mut reader = BufReader::new(&pipe);
            let mut ask = |bytes: &[u8]| -> io::Result<Response> {
                (&pipe).write_all(bytes)?;
                let mut line = String::new();
                reader.read_line(&mut line)?;
                Ok(serde_json::from_str(&line)?)
            };
            Ok((ask(bytes)?, ask(PING)?))
        };
        match attempt() {
            Ok((refusal, ping)) if !refusal.ok && ping.ok => Ok(refusal.error.unwrap_or_default()),
            Ok((refusal, _)) if refusal.ok => Err("the island accepted it".into()),
            Ok(_) => Err("the connection stopped answering afterwards".into()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(windows)]
fn main() {
    // (`args()` panics on an argument that is not Unicode, as the name of a file can be)
    let args: Result<Vec<String>, _> = std::env::args_os().skip(1).map(std::ffi::OsString::into_string).collect();
    let Ok(args) = args else {
        eprintln!("isle: an argument is not valid Unicode");
        std::process::exit(2);
    };
    std::process::exit(cli::run(&args));
}

#[cfg(not(windows))]
fn main() {}
