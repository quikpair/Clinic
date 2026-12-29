//! Hybrid logical clock: a timestamp that never goes backwards on one device and orders changes across devices
//! even when their clocks disagree (doc 03). Packed into one i64: 48 bits of milliseconds, 16 bits of counter.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Hlc(pub i64);

impl Hlc {
    pub fn new(millis: i64, counter: u16) -> Self {
        Hlc((millis << 16) | counter as i64)
    }
    pub fn millis(self) -> i64 {
        self.0 >> 16
    }
    pub fn counter(self) -> u16 {
        (self.0 & 0xFFFF) as u16
    }
}

/// The clock state of one device.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    last: Hlc,
}

impl Clock {
    pub fn new(last: Hlc) -> Self {
        Clock { last }
    }

    /// Timestamp for a local change at wall time `now_ms`.
    pub fn tick(&mut self, now_ms: i64) -> Hlc {
        // A full counter runs into the next millisecond: two changes never get the same stamp.
        let next = if now_ms > self.last.millis() { Hlc::new(now_ms, 0) } else { Hlc(self.last.0 + 1) };
        self.last = next;
        next
    }

    pub fn last(&self) -> Hlc {
        self.last
    }

    /// Merge a timestamp received from another device.
    pub fn observe(&mut self, remote: Hlc, now_ms: i64) -> Hlc {
        let wall = now_ms.max(self.last.millis()).max(remote.millis());
        let newest = self.last.max(remote);
        self.last = if wall == newest.millis() { Hlc(newest.0 + 1) } else { Hlc::new(wall, 0) };
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_goes_backwards() {
        let mut c = Clock::default();
        let a = c.tick(1_000);
        let b = c.tick(900); // wall clock moved back
        let d = c.tick(1_000);
        assert!(a < b && b < d);
        let e = c.observe(Hlc::new(5_000, 3), 1_100);
        assert_eq!(e.millis(), 5_000);
        assert_eq!(e.counter(), 4);
        assert!(c.tick(1_200) > e);
        // The counter never stops: the clock runs on into the next millisecond.
        let mut c = Clock::new(Hlc::new(9_000, u16::MAX));
        let a = c.tick(1_000);
        assert!(a > Hlc::new(9_000, u16::MAX) && a.millis() == 9_001);
    }
}
