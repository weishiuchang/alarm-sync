//! A hybrid logical clock: stamps that follow wall time, but where a change made after hearing
//! another always sorts after it, even when device clocks disagree.

use crate::msg::Stamp;

/// The latest time and counter this device has made or seen.
#[derive(Clone, Debug, Default)]
pub struct Hlc {
    wall: i64,
    count: u32,
}

impl Hlc {
    /// Makes a stamp for a change made now and returns it.
    ///
    /// * `now` - The wall time, in milliseconds since 1970.
    /// * `me` - The id of this device.
    pub fn stamp(&mut self, now: i64, me: &str) -> Stamp {
        if now > self.wall {
            self.wall = now;
            self.count = 0;
        } else {
            self.count += 1;
        }
        Stamp(self.wall, self.count, me.to_string())
    }

    /// Updates the clock with a stamp heard from another device, so later stamps sort after it.
    ///
    /// * `s` - The stamp heard.
    pub fn observe(&mut self, s: &Stamp) {
        if (s.0, s.1) > (self.wall, self.count) {
            self.wall = s.0;
            self.count = s.1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_after_hearing_one_sorts_after_it_despite_a_slow_clock() {
        let mut fast = Hlc::default();
        let mut slow = Hlc::default();
        // The Pixel ran 0.45 s ahead of the Tab on 2026-12-27 (probe/data/README.md).
        let heard = fast.stamp(1_000_450, "p7k2");
        slow.observe(&heard);
        let later = slow.stamp(1_000_100, "tb9x");
        assert!(later > heard);
    }

    #[test]
    fn stamps_made_in_the_same_millisecond_still_increase() {
        let mut h = Hlc::default();
        let a = h.stamp(5, "p7k2");
        let b = h.stamp(5, "p7k2");
        assert!(b > a);
    }
}
