//! Salary (doc 13 §4): what a month comes to from the pay and the attendance. Whole paise, rounded half up once per
//! part, so a payslip can be checked by hand.

use crate::money::div_round;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Per {
    #[default]
    Month,
    Day,
    Hour,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extra {
    pub name: String,
    pub amount: i64,
}

/// A person's pay set-up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pay {
    pub per: Per,
    /// Paise for a month, a day or an hour.
    pub amount: i64,
    /// Paise for an hour of approved overtime; not used for pay by the hour, where every hour is already paid.
    pub overtime_hour: i64,
    pub allowances: Vec<Extra>,
    /// Fixed every month: PF, ESI, professional tax, rent… as the clinic's accountant worked them out.
    pub deductions: Vec<Extra>,
}

/// The most one amount can be: ten crore rupees. Also keeps the sums far from overflowing.
const MOST: i64 = 10_000_000_000;

impl Pay {
    pub fn problem(&self) -> Option<&'static str> {
        if !(1..=MOST).contains(&self.amount) {
            return Some("Give the pay in rupees");
        }
        if !(0..=MOST).contains(&self.overtime_hour) {
            return Some("Overtime cannot be less than nothing");
        }
        let extras = || self.allowances.iter().chain(&self.deductions);
        if self.allowances.len() > 10 || self.deductions.len() > 10 {
            return Some("At most 10 allowances and 10 deductions");
        }
        if extras().any(|e| e.name.trim().is_empty() || e.name.chars().count() > 40 || !(1..=MOST).contains(&e.amount)) {
            return Some("Give each allowance and deduction a name and an amount");
        }
        None
    }
}

/// What the month was, in half days.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Time {
    /// Days in the month.
    pub month_days: i64,
    /// Days of it the person was employed.
    pub employed_days: i64,
    /// Absent, and leave without pay.
    pub unpaid_halves: i64,
    /// Worked.
    pub worked_halves: i64,
    /// Leave with pay.
    pub leave_halves: i64,
    pub worked_min: i64,
    pub overtime_min: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sum {
    pub base: i64,
    pub overtime: i64,
    pub allowances: i64,
    pub deductions: i64,
    pub advance: i64,
    pub adjust: i64,
    pub net: i64,
}

/// `advance`: what should be taken back this month. Allowances and deductions are the month's, in full, unless nothing
/// was earned. Nobody ends below zero: first the advance waits, then the deductions stop at what there is.
pub fn work_out(pay: &Pay, t: &Time, advance: i64, adjust: i64) -> Sum {
    let base = match pay.per {
        Per::Month if t.month_days > 0 => {
            let paid = (2 * t.employed_days - t.unpaid_halves).max(0);
            div_round(pay.amount * paid, 2 * t.month_days)
        }
        Per::Month => 0,
        Per::Day => div_round(pay.amount * (t.worked_halves + t.leave_halves), 2),
        Per::Hour => div_round(pay.amount * t.worked_min, 60),
    };
    let overtime = if pay.per == Per::Hour { 0 } else { div_round(pay.overtime_hour * t.overtime_min, 60) };
    let all = |v: &[Extra]| if base > 0 { v.iter().map(|e| e.amount).sum() } else { 0_i64 };
    let allowances = all(&pay.allowances);
    let earned = (base + overtime + allowances + adjust).max(0);
    let deductions = all(&pay.deductions).min(earned);
    let advance = advance.clamp(0, earned - deductions);
    Sum { base, overtime, allowances, deductions, advance, adjust, net: earned - deductions - advance }
}

/// What to take back this month. `given`: (amount, a month) oldest first; `back`: all taken back so far.
pub fn advance_due(given: &[(i64, i64)], mut back: i64) -> i64 {
    let mut due = 0;
    for (amount, monthly) in given {
        let done = back.min(*amount);
        back -= done;
        due += (amount - done).min(*monthly);
    }
    due
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monthly(rupees: i64) -> Pay {
        Pay { amount: rupees * 100, ..Pay::default() }
    }
    fn time(employed: i64, unpaid: i64) -> Time {
        Time { month_days: 30, employed_days: employed, unpaid_halves: unpaid, ..Time::default() }
    }

    #[test]
    fn a_month() {
        assert_eq!(work_out(&monthly(30_000), &time(30, 0), 0, 0).net, 3_000_000);
        // One and a half days without pay; a joiner on the 16th; more absent than there are days.
        assert_eq!(work_out(&monthly(30_000), &time(30, 3), 0, 0).base, 2_850_000);
        assert_eq!(work_out(&monthly(30_000), &time(15, 0), 0, 0).base, 1_500_000);
        assert_eq!(work_out(&monthly(30_000), &time(2, 9), 0, 0).net, 0);
        // Rounded once, half up.
        assert_eq!(work_out(&monthly(10_000), &Time { month_days: 31, employed_days: 31, unpaid_halves: 1, ..Time::default() }, 0, 0).base, 983_871);
    }

    #[test]
    fn days_and_hours() {
        let t = Time { worked_halves: 41, leave_halves: 2, worked_min: 95, overtime_min: 60, ..time(30, 5) };
        assert_eq!(work_out(&Pay { per: Per::Day, amount: 70_000, overtime_hour: 10_000, ..Pay::default() }, &t, 0, 0).net, 1_505_000 + 10_000);
        assert_eq!(work_out(&Pay { per: Per::Hour, amount: 12_000, overtime_hour: 10_000, ..Pay::default() }, &t, 0, 0).net, 19_000);
    }

    #[test]
    fn never_below_zero() {
        let x = |name: &str, amount| Extra { name: name.into(), amount };
        let p = Pay { allowances: vec![x("Travel", 100_000)], deductions: vec![x("PF", 180_000)], ..monthly(3_000) };
        let s = work_out(&p, &time(30, 0), 500_000, -20_000);
        assert_eq!((s.allowances, s.deductions, s.advance, s.net), (100_000, 180_000, 200_000, 0), "the rest of the advance waits");
        let s = work_out(&p, &time(30, 60), 500_000, 0);
        assert_eq!((s.allowances, s.deductions, s.advance, s.net), (0, 0, 0, 0));
        let s = work_out(&p, &time(30, 0), 0, 25_000);
        assert_eq!(s.net, 300_000 + 100_000 + 25_000 - 180_000);
    }

    #[test]
    fn advances() {
        let two = [(500_000, 100_000), (300_000, 200_000)];
        assert_eq!(advance_due(&two, 0), 300_000);
        assert_eq!(advance_due(&two, 450_000), 250_000, "50 left of the first");
        assert_eq!(advance_due(&two, 700_000), 100_000);
        assert_eq!(advance_due(&two, 800_000), 0);
    }

    #[test]
    fn set_up() {
        assert_eq!(monthly(100).problem(), None);
        assert!(monthly(0).problem().is_some());
        assert!(Pay { deductions: vec![Extra::default()], ..monthly(1) }.problem().is_some());
    }
}
