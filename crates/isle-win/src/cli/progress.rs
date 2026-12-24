//! Finding progress in the output of other programs, and rationing how often it is reported.

use isle_core::scrape::parse_percent;
use std::time::{Duration, Instant};

/// Longest stretch of text without a line break that is looked at as a whole.
const MAX_PIECE: usize = 4096;
/// Shortest time between two updates.
const INTERVAL: Duration = Duration::from_millis(250);

/// Where the reader is in an ANSI escape sequence.
#[derive(Clone, Copy, Default)]
enum Escape {
    #[default]
    None,
    /// After ESC.
    Start,
    /// In `ESC [ ...`, which a letter or symbol ends.
    Control,
    /// In `ESC ] ...` and its relatives, which BEL or `ESC \` ends.
    Text,
}

/// Reads output in chunks, cut anywhere, and keeps track of the last percentage in it.
#[derive(Default)]
pub struct Tracker {
    /// The text since the last line feed or carriage return, without escape sequences.
    piece: Vec<u8>,
    escape: Escape,
}

impl Tracker {
    /// The newest progress in what has been read, 0 to 1, if this chunk or the line it continues has any.
    pub fn read(&mut self, chunk: &[u8]) -> Option<f64> {
        let mut newest = None;
        for &byte in chunk {
            self.escape = match (self.escape, byte) {
                // Also ends an escape sequence that never came to its own end.
                (_, b'\n' | b'\r') => {
                    newest = last_percent(&self.piece).or(newest);
                    self.piece.clear();
                    Escape::None
                }
                (_, 0x1b) => Escape::Start,
                (Escape::None, _) => {
                    if self.piece.len() == MAX_PIECE {
                        self.piece.drain(..MAX_PIECE / 2);
                    }
                    self.piece.push(byte);
                    Escape::None
                }
                (Escape::Start, b'[') => Escape::Control,
                (Escape::Start, b']' | b'P' | b'X' | b'^' | b'_') => Escape::Text,
                (Escape::Start, b' '..=b'/') => Escape::Start,
                (Escape::Control, b'@'..=b'~') | (Escape::Text, 0x07) | (Escape::Start, _) => Escape::None,
                (inside, _) => inside,
            };
        }
        // An unfinished line counts too: many programs write the carriage return first.
        last_percent(&self.piece).or(newest)
    }
}

/// The last thing in `piece` that `parse_percent` takes for a percentage.
fn last_percent(piece: &[u8]) -> Option<f64> {
    if !piece.contains(&b'%') {
        return None;
    }
    let text = String::from_utf8_lossy(piece);
    let mut end = text.len();
    // From the right, one percent sign at a time, each with the text up to its neighbors.
    text.rmatch_indices('%').find_map(|(at, _)| {
        let sign = text[..at].rfind('%').map_or(0, |before| before + 1);
        // Rows of dots are not part of the number. Not looked for beyond the sign before, or a line
        // of URL-encoded text would be searched from its start for each of its many signs.
        let start = text[sign..at].rfind("..").map_or(sign, |dots| sign + dots + 2);
        let around = &text[start..end];
        end = at;
        // Rounded so that 42% is sent as 0.42 and not with the noise of an f32.
        parse_percent(around).map(|(fraction, _)| (fraction as f64 * 1e4).round() / 1e4)
    })
}

/// Decides when a new value may be sent: only if it changed, and not sooner than
/// `INTERVAL` after the last one.
#[derive(Default)]
pub struct Throttle {
    waiting: Option<f64>,
    sent: Option<(f64, Instant)>,
}

impl Throttle {
    /// Replaces the value that is waiting to be sent.
    pub fn offer(&mut self, value: f64) {
        self.waiting = Some(value).filter(|value| self.sent.is_none_or(|(sent, _)| sent != *value));
    }

    /// How long until the waiting value may be sent. None if none is waiting.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let wait = |(_, at): (f64, Instant)| (at + INTERVAL).saturating_duration_since(now);
        self.waiting.map(|_| self.sent.map_or(Duration::ZERO, wait))
    }

    /// The waiting value, if its time has come. It counts as sent from here on.
    pub fn take(&mut self, now: Instant) -> Option<f64> {
        if self.wait(now)? > Duration::ZERO {
            return None;
        }
        let value = self.waiting.take()?;
        self.sent = Some((value, now));
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Option<f64> {
        Tracker::default().read(text.as_bytes())
    }

    #[test]
    fn the_last_percentage_counts() {
        for (text, expected) in [
            ("", None),
            ("no percentage here\n", None),
            ("5 % of nothing%\n", Some(0.05)),
            ("10%\r20%\r30.5%\r", Some(0.305)),
            ("\r10%\r20%", Some(0.2)),
            ("10%...20%...30%", Some(0.3)),
            ("Extracting.....50.5% of it...\n", Some(0.505)),
            ("part 80%, total 40% \n", Some(0.4)),
            ("40%\nCompiling\n", Some(0.4)),
            ("100% done, 3.2 MB in 00:12\n", Some(1.0)),
            ("50% of 150%\n", Some(0.5)),
            ("50% of a%20b.zip\n", Some(0.5)),
            ("\u{1b}[32m42\u{1b}[0m%\u{1b}[K\n", Some(0.42)),
            ("\u{1b}]0;99% - title\u{7}12%\n", Some(0.12)),
            ("\u{1b}]0;99%\u{1b}\\12%\n", Some(0.12)),
            ("\u{1b}(B7%\n", Some(0.07)),
            ("\u{1b}]never closed\n8%\n", Some(0.08)),
            ("████ 65% 展開中\n", Some(0.65)),
        ] {
            assert_eq!(read(text), expected, "{text:?}");
        }
    }

    #[test]
    fn chunks_may_be_cut_anywhere() {
        let text = "\r\u{1b}[32m展開中 42.5\u{1b}[0m% done".as_bytes();
        for cut in 0..=text.len() {
            let mut tracker = Tracker::default();
            let first = tracker.read(&text[..cut]);
            assert_eq!(tracker.read(&text[cut..]).or(first), Some(0.425), "cut at {cut}");
        }
        let mut tracker = Tracker::default();
        let newest = text.iter().fold(None, |newest, byte| tracker.read(&[*byte]).or(newest));
        assert_eq!(newest, Some(0.425), "byte by byte");
    }

    #[test]
    fn endless_lines_do_not_pile_up() {
        let mut tracker = Tracker::default();
        assert_eq!(tracker.read(&vec![b'x'; 100_000]), None);
        assert!(tracker.piece.len() <= MAX_PIECE);
        assert_eq!(tracker.read(b" 42%"), Some(0.42));
    }

    #[test]
    fn values_are_sent_at_most_every_quarter_second() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut throttle = Throttle::default();
        assert_eq!((throttle.wait(at(0)), throttle.take(at(0))), (None, None));
        throttle.offer(0.1);
        assert_eq!(throttle.take(at(0)), Some(0.1), "the first goes at once");
        throttle.offer(0.2);
        assert_eq!((throttle.wait(at(100)), throttle.take(at(249))), (Some(Duration::from_millis(150)), None));
        throttle.offer(0.3);
        assert_eq!(throttle.take(at(250)), Some(0.3), "only the newest is sent");
        throttle.offer(0.3);
        assert_eq!(throttle.wait(at(900)), None, "no change, nothing to send");
        throttle.offer(0.4);
        throttle.offer(0.3);
        assert_eq!(throttle.wait(at(900)), None, "changed and back again");
    }

    #[test]
    fn a_flood_of_values_stays_within_four_a_second() {
        let start = Instant::now();
        let mut throttle = Throttle::default();
        let sent = (0..1000).filter(|ms| {
            throttle.offer(*ms as f64);
            throttle.take(start + Duration::from_millis(*ms)).is_some()
        });
        assert_eq!(sent.count(), 4);
    }
}
