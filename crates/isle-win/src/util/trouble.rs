//! Failures that repeat: logged when they start and when they are over, not each time.

use std::fmt::Display;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Trouble {
    what: &'static str,
    failing: AtomicBool,
}

impl Trouble {
    pub const fn new(what: &'static str) -> Trouble {
        Trouble { what, failing: AtomicBool::new(false) }
    }

    /// Passes a success on, and logs the first failure of a row and the success that ends it.
    pub fn check<T, E: Display>(&self, result: Result<T, E>) -> Option<T> {
        let was_failing = self.failing.swap(result.is_err(), Ordering::Relaxed);
        match &result {
            Err(e) if !was_failing => log::warn!("{}: {e}", self.what),
            Ok(_) if was_failing => log::info!("{}: works again", self.what),
            _ => {}
        }
        result.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_is_passed_on_and_the_state_follows() {
        let trouble = Trouble::new("test");
        let failing = |trouble: &Trouble| trouble.failing.load(Ordering::Relaxed);
        assert_eq!(trouble.check(Err::<u8, _>("no")), None);
        assert!(failing(&trouble));
        assert_eq!(trouble.check(Ok::<u8, &str>(7)), Some(7));
        assert!(!failing(&trouble));
    }
}
