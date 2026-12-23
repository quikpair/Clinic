//! Doctors' revenue share (today's `practitioner_fee_rules`): a percent of a bill line (after discount, before tax)
//! or a fixed amount per unit, for all services or one, at all clinics or one, from a date. The most specific rule
//! wins; among equals the one that started last. A refund takes back the same part of the share.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// `value` in hundredths of a percent: 7000 = 70 %.
    Percent,
    /// `value` in paise per unit.
    Fixed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub service_id: Option<String>,
    pub clinic_id: Option<String>,
    pub kind: Kind,
    pub value: i64,
    /// YYYY-MM-DD, first day the rule applies.
    pub from: String,
    /// YYYY-MM-DD, last day (inclusive), if it ended.
    pub to: Option<String>,
}

impl Rule {
    fn applies(&self, service_id: Option<&str>, clinic_id: &str, day: &str) -> bool {
        self.from.as_str() <= day
            && self.to.as_deref().is_none_or(|t| day <= t)
            && self.service_id.as_deref().is_none_or(|s| Some(s) == service_id)
            && self.clinic_id.as_deref().is_none_or(|c| c == clinic_id)
    }

    fn rank(&self) -> u8 {
        u8::from(self.service_id.is_some()) * 2 + u8::from(self.clinic_id.is_some())
    }
}

/// The doctor's rule for one service at one clinic on one day.
pub fn pick<'a>(rules: &'a [Rule], service_id: Option<&str>, clinic_id: &str, day: &str) -> Option<&'a Rule> {
    rules.iter().filter(|r| r.applies(service_id, clinic_id, day)).max_by(|a, b| a.rank().cmp(&b.rank()).then_with(|| a.from.cmp(&b.from)))
}

/// The share of one line. `base` is the line after discount, before tax; never more than that.
pub fn share(rule: &Rule, base: i64, quantity: i64) -> i64 {
    let v = match rule.kind {
        Kind::Percent => (base * rule.value + 5_000) / 10_000,
        Kind::Fixed => rule.value * quantity,
    };
    v.clamp(0, base.max(0))
}

/// What a refund of `refund` out of a bill of `bill_total` takes back from a share of `share`.
pub fn taken_back(share: i64, refund: i64, bill_total: i64) -> i64 {
    if bill_total <= 0 {
        return share;
    }
    ((share as i128 * refund.min(bill_total) as i128 + bill_total as i128 / 2) / bill_total as i128) as i64
}

/// "70 %" or "₹100.00 each"-style text is the UI's; this checks what may be saved.
pub fn check(kind: Kind, value: i64) -> Result<(), &'static str> {
    match kind {
        Kind::Percent if !(1..=10_000).contains(&value) => Err("A share is between 0.01 % and 100 %"),
        Kind::Fixed if value <= 0 => Err("Give the amount"),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(service: Option<&str>, clinic: Option<&str>, kind: Kind, value: i64, from: &str, to: Option<&str>) -> Rule {
        Rule {
            id: format!("{service:?}{clinic:?}{from}"),
            service_id: service.map(String::from),
            clinic_id: clinic.map(String::from),
            kind,
            value,
            from: from.into(),
            to: to.map(String::from),
        }
    }

    #[test]
    fn most_specific_rule_wins() {
        let rules = vec![
            rule(None, None, Kind::Percent, 5_000, "2026-01-01", None),
            rule(None, None, Kind::Percent, 6_000, "2026-06-01", None),
            rule(Some("ecg"), None, Kind::Fixed, 10_000, "2026-01-01", None),
            rule(Some("ecg"), Some("north"), Kind::Fixed, 15_000, "2026-01-01", Some("2026-11-30")),
        ];
        assert_eq!(pick(&rules, Some("consult"), "main", "2026-03-01").unwrap().value, 5_000);
        assert_eq!(pick(&rules, Some("consult"), "main", "2026-12-23").unwrap().value, 6_000, "the later general rule");
        assert_eq!(pick(&rules, Some("ecg"), "main", "2026-12-23").unwrap().value, 10_000);
        assert_eq!(pick(&rules, Some("ecg"), "north", "2026-11-30").unwrap().value, 15_000);
        assert_eq!(pick(&rules, Some("ecg"), "north", "2026-12-01").unwrap().value, 10_000, "ended");
        assert!(pick(&rules, None, "main", "2025-12-31").is_none());
    }

    #[test]
    fn shares_and_refunds() {
        let pct = rule(None, None, Kind::Percent, 7_000, "2026-01-01", None);
        assert_eq!(share(&pct, 50_000, 1), 35_000);
        assert_eq!(share(&pct, 333, 1), 233);
        let fixed = rule(None, None, Kind::Fixed, 10_000, "2026-01-01", None);
        assert_eq!(share(&fixed, 25_000, 2), 20_000);
        assert_eq!(share(&fixed, 15_000, 2), 15_000, "never more than the line");
        assert_eq!(taken_back(35_000, 20_000, 55_000), 12_727);
        assert_eq!(taken_back(35_000, 55_000, 55_000), 35_000);
        assert!(check(Kind::Percent, 0).is_err() && check(Kind::Percent, 10_001).is_err() && check(Kind::Fixed, 1).is_ok());
    }
}
