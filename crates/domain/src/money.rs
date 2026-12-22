//! Money in paise (1 rupee = 100 paise). Never floating point.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::{Add, AddAssign, Mul, Neg, Sub, SubAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Paise(pub i64);

impl Paise {
    pub const ZERO: Paise = Paise(0);

    pub fn rupees(r: i64) -> Self {
        Paise(r * 100)
    }

    /// `self * pct / 100`, rounded half away from zero (bcmath half-up, as today's app).
    pub fn percent(self, pct: i64) -> Paise {
        Paise(div_round(self.0 * pct, 100))
    }

    /// `self * num / den`, rounded half away from zero.
    pub fn ratio(self, num: i64, den: i64) -> Paise {
        Paise(div_round(self.0 * num, den))
    }

    /// Nearest whole rupee.
    pub fn round_rupee(self) -> Paise {
        Paise(div_round(self.0, 100) * 100)
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
}

/// Integer division rounded half away from zero. `den` must be positive.
pub fn div_round(num: i64, den: i64) -> i64 {
    debug_assert!(den > 0);
    if num >= 0 { (num + den / 2) / den } else { -((-num + den / 2) / den) }
}

impl fmt::Display for Paise {
    /// `₹1,23,456.50` (Indian grouping).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let neg = self.0 < 0;
        let abs = self.0.unsigned_abs();
        let rupees = (abs / 100).to_string();
        let paise = abs % 100;
        let grouped = if rupees.len() <= 3 {
            rupees
        } else {
            let (head, tail) = rupees.split_at(rupees.len() - 3);
            let mut parts: Vec<&str> = Vec::new();
            let mut h = head;
            while h.len() > 2 {
                let (a, b) = h.split_at(h.len() - 2);
                parts.push(b);
                h = a;
            }
            if !h.is_empty() {
                parts.push(h);
            }
            parts.reverse();
            format!("{},{}", parts.join(","), tail)
        };
        write!(f, "{}₹{}.{:02}", if neg { "−" } else { "" }, grouped, paise)
    }
}

impl Add for Paise {
    type Output = Paise;
    fn add(self, o: Paise) -> Paise {
        Paise(self.0 + o.0)
    }
}
impl AddAssign for Paise {
    fn add_assign(&mut self, o: Paise) {
        self.0 += o.0;
    }
}
impl Sub for Paise {
    type Output = Paise;
    fn sub(self, o: Paise) -> Paise {
        Paise(self.0 - o.0)
    }
}
impl SubAssign for Paise {
    fn sub_assign(&mut self, o: Paise) {
        self.0 -= o.0;
    }
}
impl Neg for Paise {
    type Output = Paise;
    fn neg(self) -> Paise {
        Paise(-self.0)
    }
}
impl Mul<i64> for Paise {
    type Output = Paise;
    fn mul(self, q: i64) -> Paise {
        Paise(self.0 * q)
    }
}
impl std::iter::Sum for Paise {
    fn sum<I: Iterator<Item = Paise>>(iter: I) -> Paise {
        iter.fold(Paise::ZERO, |a, b| a + b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_indian_grouping() {
        assert_eq!(Paise(0).to_string(), "₹0.00");
        assert_eq!(Paise(98_50).to_string(), "₹98.50");
        assert_eq!(Paise(1_234_56).to_string(), "₹1,234.56");
        assert_eq!(Paise(12_34_567_00).to_string(), "₹12,34,567.00");
        assert_eq!(Paise(-5_00).to_string(), "−₹5.00");
    }

    #[test]
    fn rounds_half_up() {
        assert_eq!(Paise(45_050).percent(5), Paise(2_253)); // 2252.5 -> 2253
        assert_eq!(Paise(42_850).round_rupee(), Paise(42_900));
        assert_eq!(Paise(42_849).round_rupee(), Paise(42_800));
        assert_eq!(div_round(-5, 2), -3);
    }
}
