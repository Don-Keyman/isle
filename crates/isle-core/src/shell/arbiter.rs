//! Which activity gets the pill and which the bubble. Pure logic over what the modules report.

use crate::modules::{Activity, Kind};

/// One activity of one module, as collected this update.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Index of the module in the registry.
    pub module: usize,
    pub activity: Activity,
}

/// Who shows where, as indexes into the entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Roles {
    /// Owns the pill right now: the newest transient, else the primary.
    pub pill: Option<usize>,
    /// The live activity the pill belongs to when no transient has it.
    pub primary: Option<usize>,
    /// The second live activity, shown beside the pill.
    pub bubble: Option<usize>,
}

/// The live entries, best first: by priority, the newer of two equals, then registry order.
pub fn ranked(entries: &[Entry]) -> Vec<usize> {
    let mut live: Vec<usize> = (0..entries.len()).filter(|&i| entries[i].activity.kind == Kind::Live).collect();
    live.sort_by(|&a, &b| {
        let (a, b) = (&entries[a].activity, &entries[b].activity);
        b.priority.cmp(&a.priority).then(b.since.total_cmp(&a.since))
    });
    live
}

/// `picked` is the live activity the user chose (module index, key); it is the primary for
/// as long as it stays live and the choice holds (see [`outdone`]).
pub fn arbitrate(entries: &[Entry], picked: Option<(usize, &str)>, now: f64) -> Roles {
    let live = ranked(entries);
    let is_picked = |&i: &usize| picked == Some((entries[i].module, entries[i].activity.key.as_str()));
    let primary = live.iter().copied().find(is_picked).or(live.first().copied());
    // Priority 0 is filler (the idle clock): it never rides along as the bubble.
    let bubble = live.iter().copied().find(|&i| Some(i) != primary && entries[i].activity.priority > 0);
    let showing = |i: &usize| matches!(entries[*i].activity.kind, Kind::Transient { until } if until > now);
    let transient = (0..entries.len()).filter(showing).max_by(|&a, &b| {
        let (a, b) = (&entries[a].activity, &entries[b].activity);
        a.since.total_cmp(&b.since).then(a.priority.cmp(&b.priority))
    });
    Roles { pill: transient.or(primary), primary, bubble }
}

/// Whether the user's choice is over: a live activity that ranks above it began at `picked_at`
/// or later. One that was there when the user chose does not end it.
pub fn outdone(entries: &[Entry], picked: (usize, &str), picked_at: f64) -> bool {
    let live = ranked(entries);
    let mut above = live.iter().map(|&i| &entries[i]).take_while(|e| picked != (e.module, e.activity.key.as_str()));
    above.any(|e| e.activity.since >= picked_at)
}

/// The live entry `steps` places after the primary in ranked order, wrapping round: what
/// the wheel over the pill picks. None when there is nothing to switch to.
pub fn cycle(entries: &[Entry], primary: Option<usize>, steps: i32) -> Option<usize> {
    let live = ranked(entries);
    let at = live.iter().position(|&i| Some(i) == primary)?;
    let next = live[(at as i32 + steps).rem_euclid(live.len() as i32) as usize];
    (Some(next) != primary).then_some(next)
}

/// When the next transient that is showing ends.
pub fn next_expiry(entries: &[Entry], now: f64) -> Option<f64> {
    let ends = entries.iter().filter_map(|e| match e.activity.kind {
        Kind::Transient { until } if until > now => Some(until),
        _ => None,
    });
    ends.min_by(f64::total_cmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(module: usize, key: &str, priority: u8, since: f64) -> Entry {
        Entry { module, activity: Activity::live(key, priority, since) }
    }

    fn transient(module: usize, key: &str, since: f64, until: f64) -> Entry {
        Entry { module, activity: Activity::transient(key, 100, since, until) }
    }

    fn roles<'a>(entries: &'a [Entry], picked: Option<(usize, &str)>, now: f64) -> (Option<&'a str>, Option<&'a str>, Option<&'a str>) {
        let r = arbitrate(entries, picked, now);
        let key = |i: Option<usize>| i.map(|i| entries[i].activity.key.as_str());
        (key(r.pill), key(r.primary), key(r.bubble))
    }

    #[test]
    fn nothing_to_show_gives_nobody_a_role() {
        assert_eq!(arbitrate(&[], None, 0.0), Roles::default());
        assert_eq!(cycle(&[], None, 1), None);
    }

    #[test]
    fn the_highest_priority_owns_the_pill_and_the_next_is_the_bubble() {
        let entries = [live(0, "clock", 0, 0.0), live(1, "music", 40, 5.0), live(2, "timer", 60, 3.0)];
        assert_eq!(roles(&entries, None, 10.0), (Some("timer"), Some("timer"), Some("music")));
        // the filler shows alone, and is nobody's bubble
        assert_eq!(roles(&entries[..1], None, 10.0), (Some("clock"), Some("clock"), None));
        assert_eq!(roles(&entries[..2], None, 10.0), (Some("music"), Some("music"), None));
    }

    #[test]
    fn of_two_equals_the_newer_wins_and_then_the_earlier_in_the_registry() {
        let entries = [live(3, "old", 50, 1.0), live(3, "new", 50, 2.0)];
        assert_eq!(roles(&entries, None, 10.0), (Some("new"), Some("new"), Some("old")));
        let twins = [live(1, "first", 50, 1.0), live(2, "second", 50, 1.0)];
        assert_eq!(roles(&twins, None, 10.0), (Some("first"), Some("first"), Some("second")));
    }

    #[test]
    fn the_users_pick_is_the_primary_while_it_lives() {
        let entries = [live(0, "clock", 0, 0.0), live(1, "music", 40, 5.0), live(2, "timer", 60, 3.0)];
        assert_eq!(roles(&entries, Some((1, "music")), 10.0), (Some("music"), Some("music"), Some("timer")));
        assert_eq!(roles(&entries, Some((0, "clock")), 10.0), (Some("clock"), Some("clock"), Some("timer")));
        // the same key in another module is another activity, and a pick that has ended counts for nothing
        assert_eq!(roles(&entries, Some((2, "music")), 10.0).0, Some("timer"));
        assert_eq!(roles(&entries, Some((1, "gone")), 10.0).0, Some("timer"));
    }

    #[test]
    fn a_pick_is_outdone_by_what_ranks_above_it_and_began_after_it() {
        let entries = [live(0, "clock", 0, 0.0), live(1, "music", 40, 5.0), live(2, "timer", 60, 3.0), transient(4, "volume", 9.0, 99.0)];
        assert!(!outdone(&entries, (1, "music"), 8.0), "the timer was there; the transient is no rival");
        assert!(outdone(&entries, (1, "music"), 2.0), "the timer began after the pick");
        assert!(outdone(&entries, (1, "music"), 3.0), "or with it: it was not on screen when the user chose");
        assert!(!outdone(&entries, (2, "timer"), 4.0), "the music began later, and ranks below");
        assert!(outdone(&entries, (0, "clock"), 4.0), "anything ranks above the clock");
    }

    #[test]
    fn the_newest_transient_takes_the_pill_and_hands_it_back() {
        let mut entries = vec![live(1, "music", 40, 5.0), live(2, "timer", 60, 3.0)];
        entries.push(transient(4, "volume", 20.0, 22.0));
        assert_eq!(roles(&entries, None, 21.0), (Some("volume"), Some("timer"), Some("music")));
        // a newer one takes over; when it ends, the older one is still showing
        entries.push(transient(5, "caps", 21.0, 21.5));
        assert_eq!(roles(&entries, None, 21.2).0, Some("caps"));
        assert_eq!(roles(&entries, None, 21.7).0, Some("volume"));
        assert_eq!(next_expiry(&entries, 21.2), Some(21.5));
        assert_eq!(next_expiry(&entries, 21.7), Some(22.0));
        // all over: back to the primary, even if the module still lists them
        assert_eq!(roles(&entries, None, 22.0), (Some("timer"), Some("timer"), Some("music")));
        assert_eq!(next_expiry(&entries, 22.0), None);
        // a transient alone still shows, and is never primary or bubble
        assert_eq!(roles(&entries[2..3], None, 21.0), (Some("volume"), None, None));
    }

    #[test]
    fn the_wheel_steps_through_the_live_activities_in_order() {
        let entries = [live(0, "clock", 0, 0.0), live(1, "music", 40, 5.0), live(2, "timer", 60, 3.0), transient(4, "volume", 9.0, 99.0)];
        let key = |i: Option<usize>| i.map(|i| entries[i].activity.key.as_str());
        let primary = arbitrate(&entries, None, 10.0).primary;
        assert_eq!(key(cycle(&entries, primary, 1)), Some("music"));
        assert_eq!(key(cycle(&entries, primary, 2)), Some("clock"));
        assert_eq!(key(cycle(&entries, primary, 3)), None, "a full turn is no change");
        assert_eq!(key(cycle(&entries, primary, -1)), Some("clock"));
        assert_eq!(cycle(&entries[..1], Some(0), 1), None, "one activity: nothing to switch to");
    }
}
