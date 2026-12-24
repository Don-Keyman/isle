//! Turning what other apps happen to show (window titles, partial download files)
//! into progress. Pure logic, no OS. Timestamps are seconds on any monotonic clock.

use crate::sys::{DownloadItem, DownloadPhase};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// How long a title's progress outlives its percentage: titles flicker between files.
const LINGER: f64 = 3.0;
/// A percentage has to go on rising for this long before it counts: the steps of a zoom come faster.
const RISING: f64 = 5.0;
/// A percentage that has stood still this long is a level, or no longer worth showing.
const TITLE_STALL: f64 = 60.0;
/// One that was hidden for standing still and then gets to 100% has finished only if it was
/// nearly there: a level that is turned up all the way was not.
const NEARLY: f32 = 0.95;
/// Same for a partial file that has stopped growing.
const DOWNLOAD_STALL: f64 = 120.0;
/// Download speed is averaged over this many seconds.
const SPEED_WINDOW: f64 = 5.0;
/// What browsers (and yt-dlp) append to a file that is still being written.
const PARTIAL_SUFFIXES: [&str; 5] = ["crdownload", "part", "partial", "download", "opdownload"];

/// Finds a percentage in a window title. Returns it as 0..=1 with the rest of the title.
pub fn parse_percent(title: &str) -> Option<(f32, String)> {
    title.match_indices('%').find_map(|(at, _)| {
        let after = &title[at + 1..];
        let head = title[..at].trim_end();
        let before = head.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ',');
        // Glued to letters it is something else: "%20" in a URL, "x50%" in a file name.
        let glued = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
        if glued(after.chars().next()) || glued(before.chars().next_back()) {
            return None;
        }
        let number = &head[before.len()..];
        // A sign means a change ("+1.25%" in a stock ticker), and "1,234" is a thousand.
        let thousands = number.rsplit_once(',').is_some_and(|(_, digits)| digits.len() == 3);
        if thousands || before.ends_with(['+', '-', '−']) {
            return None;
        }
        let value: f32 = number.replace(',', ".").parse().ok()?;
        (0.0..=100.0).contains(&value).then(|| (value / 100.0, join_around(before, after)))
    })
}

/// Joins what stood on both sides of the percentage, without the brackets or doubled
/// separators it leaves behind.
fn join_around(before: &str, after: &str) -> String {
    let (mut a, mut b) = (before.trim(), after.trim());
    for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
        if let (Some(x), Some(y)) = (a.strip_suffix(open), b.strip_prefix(close)) {
            (a, b) = (x.trim_end(), y.trim_start());
        }
    }
    let sep = |c: char| c.is_whitespace() || "-–—|:•·,".contains(c);
    let (a_bare, b_bare) = (a.trim_end_matches(sep), b.trim_start_matches(sep));
    if a_bare.is_empty() || b_bare.is_empty() {
        return format!("{a_bare}{b_bare}");
    }
    let a = if b_bare == b { a } else { a_bare };
    let gap = if b.starts_with([':', ',']) { "" } else { " " };
    format!("{a}{gap}{b}")
}

/// A window title that has proven to be a progress display.
#[derive(Clone, Debug, PartialEq)]
pub struct TitleProgress {
    pub id: u64,
    /// The title without the percentage.
    pub title: String,
    /// 0..=1.
    pub fraction: f32,
}

struct Seen {
    /// The title without its numbers. Only a percentage that rises while this stays the
    /// same counts: two browser tabs saying "20% off" and "50% off" are not progress.
    skeleton: String,
    fraction: f32,
    /// Rises in a row, and when the first and the last of them came. Two that are `RISING`
    /// apart make it progress; batteries, gauges and zoom levels rarely get there.
    rises: u32,
    rising_since: f64,
    rose_at: f64,
    /// When the title last had a percentage.
    at: f64,
    shown: Option<(TitleProgress, f64)>,
}

impl Seen {
    fn proven(&self) -> bool {
        // (what still shows has been proven before: this is only its next file)
        self.rises >= 2 && (self.shown.is_some() || self.rose_at - self.rising_since >= RISING)
    }
}

/// Decides which windows are showing progress, from regular snapshots of all titles.
#[derive(Default)]
pub struct TitleTracker {
    seen: BTreeMap<u64, Seen>,
}

impl TitleTracker {
    /// `windows` is every window's (id, title). Returns every window in progress.
    pub fn update(&mut self, now: f64, windows: &[(u64, String)]) -> Vec<TitleProgress> {
        for (id, title) in windows {
            let Some((fraction, title)) = parse_percent(title) else { continue };
            let skeleton: String = title.chars().filter(|c| !matches!(c, '0'..='9' | '.' | ',')).collect();
            let s = self.seen.entry(*id).or_insert_with(|| Seen {
                skeleton: skeleton.clone(),
                fraction,
                rises: 0,
                rising_since: now,
                rose_at: now,
                at: now,
                shown: None,
            });
            let same_text = s.skeleton == skeleton;
            let was_progress = s.shown.is_some() || (same_text && s.proven() && s.fraction >= NEARLY);
            if fraction < s.fraction {
                s.rises = 0;
                s.shown = None;
            } else if !same_text {
                s.rises = 0; // what was shown lingers, in case this is only the next file
            } else if fraction > s.fraction {
                if s.rises == 0 {
                    s.rising_since = now;
                }
                s.rises += 1;
                s.rose_at = now;
            }
            s.skeleton = skeleton;
            s.fraction = fraction;
            s.at = now;
            // The last step often changes the text too ("99% - Job" to "100% - Done"). Reaching
            // 100% only means something for what was already known to be progress.
            let finished = fraction >= 1.0 && was_progress;
            if finished || (fraction < 1.0 && s.proven() && now - s.rose_at < TITLE_STALL) {
                s.shown = Some((TitleProgress { id: *id, title, fraction }, now));
            } else if fraction >= 1.0 {
                s.rises = 0; // got here without ever being progress
            } else if s.rises >= 2 {
                s.shown = None; // it stands still
            }
        }
        self.seen.retain(|_, s| now - s.at < LINGER);
        let mut out = Vec::new();
        for s in self.seen.values_mut() {
            if let Some((p, _)) = s.shown.take_if(|(p, at)| now - *at >= LINGER || p.fraction >= 1.0) {
                // Finished: say so once, then start over.
                if p.fraction >= 1.0 {
                    s.rises = 0;
                    out.push(p);
                }
            } else if let Some((p, _)) = &s.shown {
                out.push(p.clone());
            }
        }
        out
    }
}

struct Partial {
    file: String,
    bytes: u64,
    /// False for dead downloads: found at startup and not growing since, or stalled for long.
    live: bool,
    grew_at: f64,
    samples: VecDeque<(f64, u64)>,
}

impl Partial {
    fn new(file: &str, live: bool) -> Partial {
        Partial { file: file.to_string(), bytes: 0, live, grew_at: 0.0, samples: VecDeque::new() }
    }

    fn sample(&mut self, now: f64, bytes: u64) {
        let grew = !self.samples.is_empty() && bytes > self.bytes;
        if grew || self.samples.is_empty() {
            self.grew_at = now;
        }
        self.live = grew || (self.live && now - self.grew_at < DOWNLOAD_STALL);
        self.bytes = bytes;
        self.samples.push_back((now, bytes));
        while self.samples.front().is_some_and(|(t, _)| now - t > SPEED_WINDOW) {
            self.samples.pop_front();
        }
    }

    fn item(&self, phase: DownloadPhase) -> DownloadItem {
        let (first, last) = (self.samples[0], self.samples[self.samples.len() - 1]);
        let secs = last.0 - first.0;
        let stem = partial_stem(&self.file).unwrap_or(&self.file);
        DownloadItem {
            path: self.file.clone(),
            // Chrome's placeholder until the user accepts the file.
            name: if stem.starts_with("Unconfirmed ") { "Download" } else { stem }.to_string(),
            bytes: self.bytes,
            total: None,
            bytes_per_sec: if secs > 0.0 { last.1.saturating_sub(first.1) as f64 / secs } else { 0.0 },
            phase,
        }
    }
}

/// `a.zip.crdownload` -> `a.zip`; None if this is not a partial file.
pub fn partial_stem(file: &str) -> Option<&str> {
    let (stem, ext) = file.rsplit_once('.')?;
    let known = PARTIAL_SUFFIXES.iter().any(|s| ext.eq_ignore_ascii_case(s));
    (known && !stem.is_empty()).then_some(stem)
}

/// One of the files that yt-dlp makes on the way to the one that was asked for: a format it
/// merges later (`Title [id].f137.mp4`) or a fragment of one (`Title.mp4.part-Frag12`).
/// `name` is without the suffix of a partial file.
fn intermediate(name: &str) -> bool {
    let number = |digits: &str| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    let format = name.rsplit_once('.').and_then(|(rest, _)| rest.rsplit_once(".f")).is_some_and(|(_, id)| number(id));
    format || name.rsplit_once("-Frag").is_some_and(|(_, n)| number(n))
}

/// One file in a folder listing.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub size: u64,
    /// Last write time, in any unit.
    pub modified: u64,
}

/// Follows downloads through snapshots of the folder they land in.
#[derive(Default)]
pub struct DownloadTracker {
    partials: Vec<Partial>,
    /// Complete files in the previous listing; None before the first one.
    files: Option<HashMap<String, Listed>>,
}

impl DownloadTracker {
    /// `listing` is every file in the folder. Returns downloads in flight, plus those that
    /// ended since the last call, but for parts of a download that end. `path` in the results is the bare file name.
    pub fn update(&mut self, now: f64, listing: &[Listed]) -> Vec<DownloadItem> {
        let first = self.files.is_none();
        let previous = self.files.take().unwrap_or_default();
        let (partials, files): (Vec<_>, Vec<_>) = listing.iter().partition(|f| partial_stem(&f.name).is_some());
        // Files that appeared or changed since last time: what a finished download can have become.
        let mut fresh: Vec<_> = files.iter().filter(|f| previous.get(&f.name) != Some(**f)).collect();

        let (kept, mut gone): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.partials).into_iter().partition(|p| partials.iter().any(|f| f.name == p.file));
        self.partials = kept;
        // Exact names choose first, so a guess cannot take another download's file.
        // Smaller than what was already downloaded is a placeholder, not the result.
        let exact = |f: &Listed, p: &Partial| f.size >= p.bytes && Some(f.name.as_str()) == partial_stem(&p.file);
        gone.sort_by_key(|p| !fresh.iter().any(|f| exact(f, p)));

        let mut out = Vec::new();
        for mut p in gone {
            // Browsers may use a temporary name throughout, so any new file of at least that size will do.
            let became = fresh
                .iter()
                .position(|f| exact(f, &p))
                .or_else(|| fresh.iter().position(|f| f.size >= p.bytes));
            if let Some(i) = became {
                let f = fresh.swap_remove(i);
                let ended = DownloadItem { path: f.name.clone(), name: f.name.clone(), bytes: f.size, ..p.item(DownloadPhase::Finished) };
                // (one that is only part of a download just goes: the island announces what was asked for)
                let part = intermediate(partial_stem(&p.file).unwrap_or(&p.file)) || intermediate(&f.name);
                out.extend((p.live && !part).then_some(ended));
                continue;
            }
            // Or the partial file itself was renamed, once the browser knew the real name.
            let renamed = partials.iter().find(|f| f.size >= p.bytes && !self.partials.iter().any(|k| k.file == f.name));
            if let Some(f) = renamed {
                p.file = f.name.clone();
                self.partials.push(p);
            } else if p.live {
                out.push(p.item(DownloadPhase::Cancelled));
            }
        }

        for f in partials {
            let i = self.partials.iter().position(|p| p.file == f.name).unwrap_or_else(|| {
                self.partials.push(Partial::new(&f.name, !first));
                self.partials.len() - 1
            });
            self.partials[i].sample(now, f.size);
        }
        self.files = Some(files.into_iter().map(|f| (f.name.clone(), f.clone())).collect());
        out.extend(self.partials.iter().filter(|p| p.live).map(|p| p.item(DownloadPhase::Active)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::DownloadPhase::{Active, Cancelled, Finished};

    fn parsed(title: &str) -> Option<(i32, String)> {
        parse_percent(title).map(|(f, t)| ((f * 1000.0).round() as i32, t))
    }

    #[test]
    fn parses_percentages_and_cleans_titles() {
        for (title, permille, rest) in [
            ("37% - HandBrake", 370, "HandBrake"),
            ("Extracting 12.5 %", 125, "Extracting"),
            ("Extracting 12,5 %", 125, "Extracting"),
            ("[ 45%] Building", 450, "Building"),
            ("setup.exe (8%) - Downloader", 80, "setup.exe - Downloader"),
            ("Copy - 40% - App", 400, "Copy - App"),
            ("100% Orange Juice", 1000, "Orange Juice"),
            ("Copying 40%: a.txt", 400, "Copying: a.txt"),
            ("0%", 0, ""),
            ("展開中 50%", 500, "展開中"),
            ("file (final) 7%", 70, "file (final)"),
            ("150% zoom, 20% done", 200, "150% zoom, done"),
        ] {
            assert_eq!(parsed(title), Some((permille, rest.to_string())), "{title}");
        }
    }

    #[test]
    fn rejects_things_that_are_not_percentages() {
        for title in ["", "%", "Notepad", "150%", "a%20b", "my20%20file", "v1.2.3%", "x50%", "1,234%", "12,345 %", "99999999999999999999%"] {
            assert_eq!(parsed(title), None, "{title}");
        }
    }

    #[test]
    fn signed_percentages_are_price_changes() {
        for title in ["BTCUSD 67,123.45 ▲ +1.25%", "ETH -0.5%", "SPX \u{2212}2%", "NVDA 181.20 (+3.1 %) - Chart"] {
            assert_eq!(parsed(title), None, "{title}");
        }
        let mut t = TitleTracker::default();
        for s in 0..10 {
            assert!(see(&mut t, s as f64, &format!("BTCUSD 67,12{s}.45 ▲ +1.2{s}%")).is_empty());
        }
    }

    /// Feeds one window's title; returns what is reported as percentages.
    fn see(t: &mut TitleTracker, now: f64, title: &str) -> Vec<i32> {
        let out = t.update(now, &[(7, title.to_string())]);
        assert!(out.iter().all(|p| p.id == 7));
        out.iter().map(|p| (p.fraction * 100.0).round() as i32).collect()
    }

    #[test]
    fn a_percentage_that_never_changes_is_never_reported() {
        let mut t = TitleTracker::default();
        for s in 0..100 {
            assert!(see(&mut t, s as f64, "100% Orange Juice").is_empty());
        }
    }

    /// Rises 49, 50, 51 at seconds -5, -4 and 2, after which the window is reported.
    fn running() -> TitleTracker {
        let mut t = TitleTracker::default();
        assert!(see(&mut t, -5.0, "49% - Job").is_empty());
        assert!(see(&mut t, -4.0, "50% - Job").is_empty());
        see(&mut t, -1.0, "50% - Job");
        assert_eq!(see(&mut t, 1.9, "51% - Job"), [51]);
        see(&mut t, 2.0, "51% - Job");
        t
    }

    #[test]
    fn reported_after_rising_twice() {
        let mut t = TitleTracker::default();
        see(&mut t, 0.0, "50% - Job");
        for s in 1..=5 {
            assert!(see(&mut t, s as f64, &format!("{}% - Job", 50 + s)).is_empty(), "{s} s: it may still be a zoom");
        }
        let out = t.update(6.0, &[(7, "56% - Job".to_string())]);
        assert_eq!(out, [TitleProgress { id: 7, title: "Job".into(), fraction: 0.56 }], "five seconds after the first rise");
        // two rises that far apart will do; standing still in between neither helps nor hurts
        let mut t = TitleTracker::default();
        see(&mut t, 0.0, "50% - Job");
        for s in 1..=8 {
            assert!(see(&mut t, s as f64, "51% - Job").is_empty());
        }
        assert_eq!(see(&mut t, 9.0, "52% - Job"), [52]);
    }

    #[test]
    fn a_fall_hides_it_until_it_has_proven_itself_again() {
        let mut t = running();
        assert!(see(&mut t, 3.0, "50% - Job").is_empty());
        assert!(see(&mut t, 4.0, "51% - Job").is_empty());
        assert!(see(&mut t, 5.0, "52% - Job").is_empty());
        assert!(see(&mut t, 7.0, "52% - Job").is_empty());
        assert_eq!(see(&mut t, 9.0, "53% - Job"), [53]);
    }

    #[test]
    fn batteries_gauges_and_zoom_are_not_progress() {
        for readings in [&[80, 79, 78, 77][..], &[45, 30, 40, 20, 50, 35], &[100, 90, 80], &[50, 100, 100], &[50, 75, 100, 100, 100], &[25, 50, 75], &[25, 50, 75, 75, 75, 75, 75, 75, 75], &[25, 50, 75, 100, 100], &[50, 67, 75, 80, 90, 100]] {
            let mut t = TitleTracker::default();
            for (s, n) in readings.iter().enumerate() {
                assert!(see(&mut t, s as f64, &format!("photo.jpg - {n}%")).is_empty(), "{readings:?}");
            }
        }
    }

    #[test]
    fn hidden_after_a_minute_without_a_rise_and_back_when_it_moves() {
        let mut t = running();
        assert_eq!(see(&mut t, 61.0, "51% - Job"), [51]);
        assert!(see(&mut t, 62.0, "51% - Job").is_empty());
        assert!(see(&mut t, 63.0, "51% - Job").is_empty());
        assert_eq!(see(&mut t, 64.0, "52% - Job"), [52]);
    }

    #[test]
    fn switching_between_tabs_with_percentages_is_not_progress() {
        let mut t = TitleTracker::default();
        for s in 0..10 {
            let title = ["20% off hats - Browser", "50% off shoes - Browser", "70% off coats - Browser"][s % 3];
            assert!(see(&mut t, s as f64, title).is_empty());
        }
    }

    #[test]
    fn other_numbers_in_the_title_may_change() {
        let mut t = TitleTracker::default();
        see(&mut t, 0.0, "10% 1.5 MB/s file 1 of 3");
        see(&mut t, 1.0, "11% 9 MB/s file 1 of 3");
        assert_eq!(see(&mut t, 6.0, "12% 11.25 MB/s file 2 of 3"), [12]);
    }

    #[test]
    fn the_next_file_of_a_job_that_shows_need_not_prove_itself_for_as_long() {
        let mut t = running();
        assert_eq!(see(&mut t, 3.0, "52% - Other job"), [51], "what was shown lingers");
        assert_eq!(see(&mut t, 4.0, "53% - Other job"), [51]);
        assert_eq!(see(&mut t, 4.5, "54% - Other job"), [54]);
    }

    #[test]
    fn dropped_three_seconds_after_the_percentage_disappears() {
        let mut t = running();
        assert_eq!(see(&mut t, 3.0, "Job"), [51]);
        assert_eq!(see(&mut t, 4.9, "Job"), [51]);
        assert!(see(&mut t, 5.0, "Job").is_empty());
        // The same goes for a window that closes.
        let mut t = running();
        assert_eq!(t.update(4.0, &[]).len(), 1);
        assert!(t.update(5.0, &[]).is_empty());
    }

    #[test]
    fn a_brief_gap_keeps_it() {
        let mut t = running();
        assert_eq!(see(&mut t, 3.0, "Job"), [51]);
        assert_eq!(see(&mut t, 4.0, "52% - Job"), [52]);
        assert_eq!(see(&mut t, 6.0, "Job"), [52]);
    }

    #[test]
    fn hundred_percent_is_reported_once() {
        let mut t = running();
        assert_eq!(see(&mut t, 3.0, "100% - Job"), [100]);
        assert!(see(&mut t, 4.0, "100% - Job").is_empty());
        assert!(see(&mut t, 5.0, "Job").is_empty());
        // The next run in the same window has to prove itself again.
        assert!(see(&mut t, 6.0, "3% - Job").is_empty());
        assert!(see(&mut t, 7.0, "4% - Job").is_empty());
        see(&mut t, 9.5, "4% - Job");
        assert_eq!(see(&mut t, 12.0, "5% - Job"), [5]);
    }

    #[test]
    fn hundred_percent_counts_even_if_the_text_changes_with_it() {
        let mut t = running();
        let out = t.update(3.0, &[(7, "100% - Done".to_string())]);
        assert_eq!(out, [TitleProgress { id: 7, title: "Done".into(), fraction: 1.0 }]);
        assert!(see(&mut t, 4.0, "100% - Done").is_empty());
    }

    #[test]
    fn hundred_percent_after_a_long_stall_is_the_end_only_of_what_was_nearly_there() {
        let mut t = running();
        assert!(see(&mut t, 700.0, "51% - Job").is_empty());
        assert!(see(&mut t, 701.0, "100% - Job").is_empty(), "a level that was turned up");
        let mut t = running();
        assert_eq!(see(&mut t, 3.0, "99% - Job"), [99]);
        for s in 1..=30 {
            see(&mut t, 3.0 + 2.0 * s as f64, "99% - Job");
        }
        assert!(see(&mut t, 64.0, "99% - Job").is_empty());
        assert_eq!(see(&mut t, 65.0, "100% - Job"), [100], "a slow last percent");
    }

    #[test]
    fn the_parts_of_a_merged_download_are_followed_and_not_announced() {
        for (part, whole) in [
            ("Title [id].f137.mp4.part", "Title [id].f137.mp4"),
            ("Title [id].f251.webm.part", "Title [id].f251.webm"),
            ("Title [id].mp4.part-Frag12.part", "Title [id].mp4.part-Frag12"),
        ] {
            let mut t = DownloadTracker::default();
            t.update(0.0, &[]);
            assert_eq!(t.update(1.0, &files(&[(part, 10)]))[0].phase, Active, "{part}");
            assert_eq!(t.update(2.0, &files(&[(part, 20)]))[0].phase, Active, "{part}");
            assert_eq!(t.update(3.0, &files(&[(whole, 30)])), [], "{part}");
        }
        for name in ["notes.f.txt", "a.f12x.mp4", "f137.mp4", "report.pdf", "x-Frag", "x-Frag1b"] {
            assert!(!intermediate(name), "{name}");
        }
    }

    fn files(list: &[(&str, u64)]) -> Vec<Listed> {
        list.iter().map(|(n, s)| Listed { name: n.to_string(), size: *s, modified: 0 }).collect()
    }

    #[test]
    fn replacing_a_file_of_the_same_size_is_finished() {
        let mut t = DownloadTracker::default();
        t.update(0.0, &files(&[("a.zip", 9000)]));
        t.update(1.0, &files(&[("a.zip", 9000), ("a.zip.crdownload", 9000)]));
        let mut done = files(&[("a.zip", 9000)]);
        done[0].modified = 1;
        let out = t.update(2.0, &done);
        assert_eq!((out.len(), out[0].phase, out[0].path.as_str()), (1, Finished, "a.zip"));
    }

    #[test]
    fn firefox_placeholder_is_not_the_finished_file() {
        let mut t = DownloadTracker::default();
        t.update(0.0, &[]);
        t.update(1.0, &files(&[("a.zip", 0), ("a.zip.part", 10)]));
        assert_eq!(t.update(2.0, &files(&[("a.zip", 0), ("a.zip.part", 20)]))[0].phase, Active);
        let out = t.update(3.0, &files(&[("a.zip", 30)]));
        assert_eq!((out.len(), out[0].phase, out[0].bytes), (1, Finished, 30));
        // A placeholder that shows up just as the partial file goes is no finished download.
        t.update(4.0, &files(&[("a.zip", 30), ("b.zip.part", 10)]));
        let out = t.update(5.0, &files(&[("a.zip", 30), ("b.zip", 0)]));
        assert_eq!((out.len(), out[0].phase), (1, Cancelled));
    }

    #[test]
    fn a_partial_that_stops_growing_is_hidden_after_two_minutes() {
        let mut t = DownloadTracker::default();
        t.update(0.0, &[]);
        t.update(1.0, &files(&[("a.part", 10)]));
        t.update(2.0, &files(&[("a.part", 20)]));
        assert_eq!(t.update(121.0, &files(&[("a.part", 20)])).len(), 1);
        assert!(t.update(122.0, &files(&[("a.part", 20)])).is_empty());
        assert_eq!(t.update(123.0, &files(&[("a.part", 21)]))[0].phase, Active);
        assert!(!t.update(124.0, &files(&[("a.part", 21)])).is_empty());
        t.update(300.0, &files(&[("a.part", 21)]));
        assert!(t.update(301.0, &[]).is_empty(), "nothing on show, nothing to cancel");
    }

    #[test]
    fn download_runs_and_finishes() {
        let mut t = DownloadTracker::default();
        assert!(t.update(0.0, &files(&[("old.txt", 5)])).is_empty());
        let out = t.update(1.0, &files(&[("old.txt", 5), ("a.zip.crdownload", 1000)]));
        assert_eq!((out[0].phase, out[0].bytes_per_sec, out[0].total), (Active, 0.0, None));
        t.update(2.0, &files(&[("old.txt", 5), ("a.zip.crdownload", 2000)]));
        let out = t.update(3.0, &files(&[("old.txt", 5), ("a.zip.crdownload", 5000)]));
        assert_eq!(out[0].bytes_per_sec, 2000.0, "average of 1000 and 3000");
        assert_eq!((out[0].name.as_str(), out[0].path.as_str()), ("a.zip", "a.zip.crdownload"));
        let done = files(&[("old.txt", 5), ("a.zip", 6000)]);
        let out = t.update(4.0, &done);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].phase, out[0].bytes), (Finished, 6000));
        assert_eq!((out[0].name.as_str(), out[0].path.as_str()), ("a.zip", "a.zip"));
        assert!(t.update(5.0, &done).is_empty());
    }

    #[test]
    fn speed_forgets_the_past() {
        let mut t = DownloadTracker::default();
        t.update(0.0, &[]);
        t.update(1.0, &files(&[("a.part", 0)]));
        t.update(2.0, &files(&[("a.part", 1_000_000)]));
        for s in 3..=8 {
            t.update(s as f64, &files(&[("a.part", 1_000_000)]));
        }
        assert_eq!(t.update(9.0, &files(&[("a.part", 1_000_000)]))[0].bytes_per_sec, 0.0);
    }

    #[test]
    fn vanished_partial_is_cancelled_once() {
        let mut t = DownloadTracker::default();
        t.update(0.0, &files(&[("a.zip", 9000)]));
        t.update(1.0, &files(&[("a.zip", 9000), ("a.zip.part", 10)]));
        // An older file that already had the final name does not make it finished.
        let out = t.update(2.0, &files(&[("a.zip", 9000)]));
        assert_eq!((out.len(), out[0].phase, out[0].bytes), (1, Cancelled, 10));
        assert!(t.update(3.0, &files(&[("a.zip", 9000)])).is_empty());
    }

    #[test]
    fn leftover_partials_stay_silent_until_they_grow() {
        let mut t = DownloadTracker::default();
        for s in 0..5 {
            assert!(t.update(s as f64, &files(&[("dead.iso.crdownload", 10)])).is_empty());
        }
        assert_eq!(t.update(6.0, &files(&[("dead.iso.crdownload", 11)]))[0].phase, Active);
        let mut t = DownloadTracker::default();
        t.update(0.0, &files(&[("dead.iso.crdownload", 10)]));
        assert!(t.update(1.0, &[]).is_empty(), "deleting a leftover is not a cancelled download");
    }

    #[test]
    fn finishes_under_a_different_name() {
        // Chrome before the name is confirmed.
        let mut t = DownloadTracker::default();
        t.update(0.0, &[]);
        let out = t.update(1.0, &files(&[("Unconfirmed 1234.crdownload", 10)]));
        assert_eq!(out[0].name, "Download");
        let out = t.update(2.0, &files(&[("setup.exe", 20)]));
        assert_eq!((out[0].phase, out[0].name.as_str()), (Finished, "setup.exe"));
        // Firefox: a random partial name and an empty placeholder with the real one.
        t.update(3.0, &files(&[("setup.exe", 20), ("b.pdf", 0), ("xY12.pdf.part", 10)]));
        let out = t.update(4.0, &files(&[("setup.exe", 20), ("b.pdf", 30)]));
        assert_eq!((out[0].phase, out[0].name.as_str(), out[0].bytes), (Finished, "b.pdf", 30));
    }

    #[test]
    fn renamed_partial_continues() {
        let mut t = DownloadTracker::default();
        t.update(0.0, &[]);
        t.update(1.0, &files(&[("Unconfirmed 1.crdownload", 10)]));
        let out = t.update(2.0, &files(&[("a.zip.crdownload", 20)]));
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].phase, out[0].name.as_str(), out[0].bytes_per_sec), (Active, "a.zip", 10.0));
    }

    #[test]
    fn two_downloads_do_not_claim_the_same_file() {
        let mut t = DownloadTracker::default();
        t.update(0.0, &[]);
        t.update(1.0, &files(&[("Unconfirmed 1.crdownload", 5), ("b.zip.crdownload", 5)]));
        let out = t.update(2.0, &files(&[("b.zip", 6)]));
        let phase = |path: &str| out.iter().find(|d| d.path == path).map(|d| d.phase);
        assert_eq!(phase("b.zip"), Some(Finished));
        assert_eq!(phase("Unconfirmed 1.crdownload"), Some(Cancelled));
    }

    #[test]
    fn every_partial_suffix_counts() {
        for suffix in ["crdownload", "part", "partial", "download", "opdownload", "CRDOWNLOAD"] {
            let mut t = DownloadTracker::default();
            t.update(0.0, &[]);
            let out = t.update(1.0, &files(&[(&format!("a.zip.{suffix}"), 1), ("part", 1), ("x.txt", 1)]));
            assert_eq!(out.len(), 1, "{suffix}");
            assert_eq!(out[0].name, "a.zip");
        }
    }
}
