//! Human numbers (MRN, bill no., token) from per-device series, never database sequences, so two offline devices
//! never hand out the same number (doc 03 §5). Decision D-4: reserved blocks keep printed numbers short.

use serde::{Deserialize, Serialize};

/// A block of numbers reserved by one device: it may use `next..=last`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub series: String,
    pub next: i64,
    pub last: i64,
}

impl Block {
    pub fn take(&mut self) -> Option<i64> {
        if self.next > self.last {
            return None;
        }
        let n = self.next;
        self.next += 1;
        Some(n)
    }
    pub fn left(&self) -> i64 {
        (self.last - self.next + 1).max(0)
    }
}

pub fn mrn(n: i64) -> String {
    format!("CLN-{n:06}")
}

/// Bill number like `INV/2612/00418` (year+month, then the series number).
pub fn bill_no(prefix: &str, yymm: &str, n: i64) -> String {
    format!("{prefix}/{yymm}/{n:05}")
}

/// Token like `A-15`: a letter per doctor (queue), then the day's number.
pub fn token(letter: char, n: i64) -> String {
    format!("{letter}-{n:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_run_out() {
        let mut b = Block { series: "mrn".into(), next: 10, last: 11 };
        assert_eq!(b.left(), 2);
        assert_eq!(b.take(), Some(10));
        assert_eq!(b.take(), Some(11));
        assert_eq!(b.take(), None);
        assert_eq!(mrn(415), "CLN-000415");
        assert_eq!(bill_no("INV", "2612", 418), "INV/2612/00418");
        assert_eq!(token('A', 5), "A-05");
    }
}
