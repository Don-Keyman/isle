//! Reading command lines: options, percentages and durations. Errors are for the user.

use serde_json::{Map, Value};

/// What was given to a command: plain words, and options written `--name value` or `--name=value`.
#[derive(Debug, PartialEq)]
pub struct Options<'a> {
    /// Everything that is not an option, including all that follows `--`.
    pub words: Vec<&'a str>,
    /// How many of `words` came before `--`, if there was one.
    pub before_dashes: Option<usize>,
    /// Name and value in the order given; the value of a switch is empty.
    given: Vec<(&'a str, &'a str)>,
}

impl<'a> Options<'a> {
    /// `known` are the options the command has. A name ending in `=` takes a value.
    pub fn parse(args: &'a [String], known: &[&str]) -> Result<Options<'a>, String> {
        let mut options = Options { words: Vec::new(), before_dashes: None, given: Vec::new() };
        let mut args = args.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            let Some(option) = arg.strip_prefix("--") else {
                options.words.push(arg);
                continue;
            };
            if option.is_empty() {
                options.before_dashes = Some(options.words.len());
                options.words.extend(args);
                break;
            }
            let (name, inline) = option.split_once('=').map_or((option, None), |(name, value)| (name, Some(value)));
            let value = if known.iter().any(|k| k.strip_suffix('=') == Some(name)) {
                // The next option is not a value: `--title --icon x` forgot one. `--title=--x` still works.
                let next = || args.next().filter(|value| !value.starts_with("--"));
                inline.or_else(next).ok_or_else(|| format!("missing value for --{name}"))?
            } else if !known.contains(&name) {
                return Err(format!("unknown option: --{name}"));
            } else if inline.is_some() {
                return Err(format!("--{name} takes no value"));
            } else {
                ""
            };
            options.given.push((name, value));
        }
        Ok(options)
    }

    /// The words, if there are exactly as many as `names`.
    pub fn exactly<const N: usize>(&self, names: [&str; N]) -> Result<[&'a str; N], String> {
        self.words[..].try_into().map_err(|_| match self.words.get(N) {
            Some(extra) => format!("unexpected argument: {extra}"),
            None => format!("missing argument: {}", names[self.words.len()]),
        })
    }

    /// Every value the option `name` was given, in that order: for one that may be given more than once.
    pub fn values(&self, name: &str) -> Vec<&'a str> {
        self.given.iter().filter(|(given, _)| *given == name).map(|(_, value)| *value).collect()
    }
}

/// The options as they go over the pipe.
pub fn fields(options: &Options) -> Result<Map<String, Value>, String> {
    for group in [&["progress", "indeterminate"][..], &["ok", "fail", "cancel"]] {
        let mut used = group.iter().filter(|name| options.given.iter().any(|(given, _)| given == *name));
        if let (Some(a), Some(b)) = (used.next(), used.next()) {
            return Err(format!("--{a} and --{b} cannot be used together"));
        }
    }
    let mut fields = Map::new();
    for &(name, value) in &options.given {
        let bad = || format!("bad value for --{name}: {value}");
        let (key, value) = match name {
            "progress" => (name, percent(value).ok_or_else(bad)?.into()),
            "indeterminate" => (name, true.into()),
            "eta" | "seconds" => {
                let number = value.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0);
                (name, number.ok_or_else(bad)?.into())
            }
            "priority" => (name, value.parse::<u8>().map_err(|_| bad())?.into()),
            "ok" | "fail" | "cancel" => ("result", name.into()),
            _ => (name, value.into()),
        };
        fields.insert(key.into(), value);
    }
    Ok(fields)
}

/// `42`, `42%` or `42.5`, from 0 to 100, as a fraction from 0 to 1. A hair over 100 is 100: that is
/// what a script gets that adds up parts.
fn percent(text: &str) -> Option<f64> {
    let number = text.strip_suffix('%').unwrap_or(text);
    // `parse` would also take "+5", "1e1" and "inf".
    let plain = number.chars().all(|c| c.is_ascii_digit() || c == '.');
    let value = number.parse::<f64>().ok().filter(|_| plain)?;
    (value <= 100.1).then_some((value / 100.0).min(1.0))
}

/// `90` (seconds), or hours, minutes and seconds in that order, such as `1h30m`. In seconds.
pub fn duration(text: &str) -> Result<u64, String> {
    let number = |digits: &str| digits.parse::<u64>().ok().filter(|_| digits.bytes().all(|b| b.is_ascii_digit()));
    let read = || {
        if let Some(seconds) = number(text) {
            return Some(seconds);
        }
        let (mut total, mut rest) = (0u64, text);
        for (unit, seconds) in [('h', 3600), ('m', 60), ('s', 1)] {
            if let Some((digits, after)) = rest.split_once(unit) {
                total = total.checked_add(number(digits)?.checked_mul(seconds)?)?;
                rest = after;
            }
        }
        rest.is_empty().then_some(total)
    };
    match read() {
        Some(seconds @ 1..=86400) => Ok(seconds),
        Some(_) => Err(format!("the duration must be more than 0 and at most 24 hours: {text}")),
        None => Err(format!("bad duration: {text} (use 90, 5m or 1h30m)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    const KNOWN: [&str; 8] = ["title=", "progress=", "indeterminate", "eta=", "priority=", "ok", "fail", "message="];

    fn wire(args: &[&str]) -> Result<Value, String> {
        fields(&Options::parse(&strings(args), &KNOWN)?).map(Value::Object)
    }

    #[test]
    fn options_go_anywhere_in_either_spelling() {
        for args in [
            &["--title", "A b", "id", "--indeterminate", "word"][..],
            &["id", "word", "--indeterminate", "--title=A b"],
            &["id", "--title=wrong", "--indeterminate", "--title", "A b", "word"],
        ] {
            let args = strings(args);
            let options = Options::parse(&args, &KNOWN).unwrap();
            assert_eq!(options.words, ["id", "word"]);
            assert_eq!(Value::Object(fields(&options).unwrap()), json!({ "title": "A b", "indeterminate": true }));
        }
    }

    #[test]
    fn two_dashes_end_the_options() {
        let args = strings(&["--ok", "a", "--", "--title", "--", "b"]);
        let options = Options::parse(&args, &KNOWN).unwrap();
        assert_eq!((options.words, options.before_dashes), (vec!["a", "--title", "--", "b"], Some(1)));
    }

    #[test]
    fn values_may_be_empty_or_look_like_options() {
        assert_eq!(wire(&["--title="]), Ok(json!({ "title": "" })));
        assert_eq!(wire(&["--title", ""]), Ok(json!({ "title": "" })));
        assert_eq!(wire(&["--title=--a=b"]), Ok(json!({ "title": "--a=b" })));
        assert_eq!(wire(&["--title", "-5"]), Ok(json!({ "title": "-5" })));
    }

    #[test]
    fn mistakes_are_named() {
        for (args, problem) in [
            (&["--nope"][..], "unknown option: --nope"),
            (&["--nope=1"], "unknown option: --nope"),
            (&["--title"], "missing value for --title"),
            (&["--title", "--ok"], "missing value for --title"),
            (&["--title", "--", "x"], "missing value for --title"),
            (&["--ok=yes"], "--ok takes no value"),
            (&["--progress", "101"], "bad value for --progress: 101"),
            (&["--eta", "soon"], "bad value for --eta: soon"),
            (&["--eta", "-1"], "bad value for --eta: -1"),
            (&["--eta", "inf"], "bad value for --eta: inf"),
            (&["--priority", "256"], "bad value for --priority: 256"),
            (&["--progress", "1", "--indeterminate"], "--progress and --indeterminate cannot be used together"),
            (&["--fail", "--ok"], "--ok and --fail cannot be used together"),
        ] {
            assert_eq!(wire(args), Err(problem.to_string()), "{args:?}");
        }
    }

    #[test]
    fn words_are_counted() {
        let args = strings(&["a", "b"]);
        let options = Options::parse(&args, &[]).unwrap();
        assert_eq!(options.exactly(["id", "title"]), Ok(["a", "b"]));
        assert_eq!(options.exactly(["id"]), Err("unexpected argument: b".into()));
        assert_eq!(options.exactly(["id", "title", "body"]), Err("missing argument: body".into()));
    }

    #[test]
    fn an_option_given_more_than_once_keeps_every_value() {
        let args = strings(&["--title", "a", "word", "--title=b", "--ok", "--title", ""]);
        let options = Options::parse(&args, &KNOWN).unwrap();
        assert_eq!(options.values("title"), ["a", "b", ""]);
        assert_eq!((options.values("ok"), options.values("message")), (vec![""], vec![]));
    }

    #[test]
    fn options_become_numbers_and_results_on_the_wire() {
        let args = ["--progress", "42.5%", "--eta", "90", "--priority=7", "--fail", "--message", "No"];
        let expected = json!({ "progress": 0.425, "eta": 90.0, "priority": 7, "result": "fail", "message": "No" });
        assert_eq!(wire(&args), Ok(expected));
    }

    #[test]
    fn percentages() {
        for (text, fraction) in [("0", 0.0), ("42", 0.42), ("42%", 0.42), ("42.5", 0.425), ("7", 0.07), ("100%", 1.0), ("100.00000000000001", 1.0), ("100.1", 1.0)] {
            assert_eq!(percent(text), Some(fraction), "{text}");
        }
        for text in ["", "%", ".", "-1", "+5", "100.2", "1e1", "inf", "nan", "42%%", "4 2", "42 %", "0,5"] {
            assert_eq!(percent(text), None, "{text}");
        }
    }

    #[test]
    fn durations() {
        for (text, seconds) in [
            ("90", 90),
            ("1", 1),
            ("45s", 45),
            ("5m", 300),
            ("2m30s", 150),
            ("1h30m", 5400),
            ("1h5s", 3605),
            ("1h1m1s", 3661),
            ("90m", 5400),
            ("0h5m", 300),
            ("24h", 86400),
            ("86400", 86400),
        ] {
            assert_eq!(duration(text), Ok(seconds), "{text}");
        }
        for text in [
            "", "0", "0s", "0h0m", "24h1s", "86401", "-5", "+5", "+5m", "1.5h", "5x", "m", "h5m", "5m1h", "5s5m", "1h30",
            "5mm", "5 m", " 5m", "5M", "five", "99999999999999999999", "9999999999999999h",
        ] {
            assert!(duration(text).is_err(), "{text}");
        }
    }
}
