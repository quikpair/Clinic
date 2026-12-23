//! Laboratory rules (today's docs/laboratory.md): result numbers, the reference range for a patient, flags.
//! Numbers are kept in thousandths (`milli`) so 0.65 mg/dL and 7.9 % stay exact without floats.

use serde::{Deserialize, Serialize};

/// One reference range: by sex (`any`, `male`, `female`) and age in days; numeric low/high in thousandths, or an
/// expected text ("Negative").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Range {
    pub sex: String,
    pub age_min_days: Option<i64>,
    pub age_max_days: Option<i64>,
    pub low: Option<i64>,
    pub high: Option<i64>,
    pub text: Option<String>,
}

/// The range for this patient: matching sex and age; a sex-specific one beats `any`, then the narrowest age band.
pub fn pick_range<'a>(ranges: &'a [Range], sex: Option<&str>, age_days: Option<i64>) -> Option<&'a Range> {
    let sex = sex.map(|s| s.to_ascii_lowercase());
    ranges
        .iter()
        .filter(|r| r.sex == "any" || sex.as_deref() == Some(r.sex.as_str()))
        .filter(|r| match age_days {
            Some(a) => r.age_min_days.is_none_or(|m| a >= m) && r.age_max_days.is_none_or(|m| a <= m),
            // Age unknown: only ranges that do not depend on age.
            None => r.age_min_days.is_none() && r.age_max_days.is_none(),
        })
        .min_by_key(|r| (if r.sex == "any" { 1 } else { 0 }, r.age_max_days.unwrap_or(i64::MAX / 2) - r.age_min_days.unwrap_or(0)))
}

/// Days from `from` to `to` (both `YYYY-MM-DD`), for age-banded ranges.
pub fn days_between(from: &str, to: &str) -> Option<i64> {
    fn civil(s: &str) -> Option<i64> {
        let (y, m, d): (i64, i64, i64) = (s.get(..4)?.parse().ok()?, s.get(5..7)?.parse().ok()?, s.get(8..10)?.parse().ok()?);
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some(era * 146_097 + doe)
    }
    let d = civil(to)? - civil(from)?;
    (d >= 0).then_some(d)
}

/// `N`, `L`, `H`, `LL`, `HH` (beyond a critical limit) or `A` (a text result that is not the expected one).
pub fn flag_number(value: i64, range: Option<&Range>, critical_low: Option<i64>, critical_high: Option<i64>) -> &'static str {
    if critical_low.is_some_and(|c| value < c) {
        return "LL";
    }
    if critical_high.is_some_and(|c| value > c) {
        return "HH";
    }
    match range {
        Some(r) if r.low.is_some_and(|l| value < l) => "L",
        Some(r) if r.high.is_some_and(|h| value > h) => "H",
        _ => "N",
    }
}

pub fn flag_text(value: &str, range: Option<&Range>) -> &'static str {
    match range.and_then(|r| r.text.as_deref()) {
        Some(expected) if !expected.trim().eq_ignore_ascii_case(value.trim()) => "A",
        _ => "N",
    }
}

pub fn is_critical(flag: &str) -> bool {
    matches!(flag, "LL" | "HH")
}

/// "7.9" → 7900. At most `decimals` places after the point (and never more than 3); no signs other than a leading minus.
pub fn parse_milli(s: &str, decimals: u32) -> Option<i64> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) || frac.len() > decimals.min(3) as usize {
        return None;
    }
    let w: i64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let mut f = frac.to_string();
    while f.len() < 3 {
        f.push('0');
    }
    let v = w.checked_mul(1000)?.checked_add(f.parse::<i64>().ok()?)?;
    Some(if neg { -v } else { v })
}

/// 7900 with 1 decimal → "7.9"; 150000 with 0 → "150".
pub fn show_milli(v: i64, decimals: u32) -> String {
    let d = decimals.min(3);
    let neg = v < 0;
    let a = v.unsigned_abs();
    let scale = 10u64.pow(3 - d);
    // Round half up to the shown places.
    let r = (a + scale / 2) / scale;
    let p = 10u64.pow(d);
    let s = if d == 0 { format!("{r}") } else { format!("{}.{:0width$}", r / p, r % p, width = d as usize) };
    if neg && r != 0 { format!("-{s}") } else { s }
}

/// "70 – 100", "< 200", "Negative".
pub fn range_text(r: &Range, decimals: u32) -> String {
    match (r.low, r.high, r.text.as_deref()) {
        (_, _, Some(t)) => t.to_string(),
        (Some(l), Some(h), _) if h >= 999_000 => format!("> {}", show_milli(l, decimals)),
        (Some(l), Some(h), _) => format!("{} – {}", show_milli(l, decimals), show_milli(h, decimals)),
        (None, Some(h), _) => format!("< {}", show_milli(h, decimals)),
        (Some(l), None, _) => format!("> {}", show_milli(l, decimals)),
        _ => String::new(),
    }
}

/// Words for a flag, for staff.
pub fn flag_label(flag: &str) -> &'static str {
    match flag {
        "L" => "Low",
        "H" => "High",
        "LL" => "Critical low",
        "HH" => "Critical high",
        "A" => "Abnormal",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(sex: &str, min: Option<i64>, low: Option<i64>, high: Option<i64>) -> Range {
        Range { sex: sex.into(), age_min_days: min, low, high, ..Default::default() }
    }

    #[test]
    fn numbers_ranges_flags() {
        assert_eq!(parse_milli("7.9", 1), Some(7900));
        assert_eq!(parse_milli("0.65", 2), Some(650));
        assert_eq!(parse_milli("168", 0), Some(168_000));
        assert_eq!(parse_milli("1.25", 1), None, "too many places");
        assert_eq!(parse_milli("1e3", 2), None);
        assert_eq!(parse_milli("", 1), None);
        assert_eq!(show_milli(7900, 1), "7.9");
        assert_eq!(show_milli(650, 2), "0.65");
        assert_eq!(show_milli(168_000, 0), "168");
        assert_eq!(show_milli(1_250, 1), "1.3");

        let adult = 18 * 365;
        let hb = [
            r("male", Some(adult), Some(13_000), Some(17_000)),
            r("female", Some(adult), Some(12_000), Some(15_000)),
            r("any", None, Some(11_500), Some(15_500)),
        ];
        assert_eq!(pick_range(&hb, Some("female"), Some(30 * 365)).unwrap().low, Some(12_000));
        assert_eq!(pick_range(&hb, Some("male"), Some(10 * 365)).unwrap().low, Some(11_500), "child: the any range");
        assert_eq!(pick_range(&hb, None, None).unwrap().low, Some(11_500));
        let f = pick_range(&hb, Some("female"), Some(30 * 365));
        assert_eq!(flag_number(11_000, f, Some(7_000), Some(20_000)), "L");
        assert_eq!(flag_number(6_000, f, Some(7_000), Some(20_000)), "LL");
        assert_eq!(flag_number(13_000, f, None, None), "N");
        assert_eq!(flag_number(16_000, f, None, None), "H");
        let neg = Range { sex: "any".into(), text: Some("Negative".into()), ..Default::default() };
        assert_eq!(flag_text("negative", Some(&neg)), "N");
        assert_eq!(flag_text("Positive", Some(&neg)), "A");
        assert_eq!(range_text(&r("any", None, None, Some(200_000)), 0), "< 200");
        assert_eq!(range_text(&r("any", None, Some(70_000), Some(100_000)), 0), "70 – 100");
        assert_eq!(range_text(&r("any", None, Some(40_000), Some(999_000)), 0), "> 40");
        assert_eq!(days_between("2026-12-22", "2026-12-23"), Some(1));
        assert_eq!(days_between("2000-03-01", "2001-03-01"), Some(365));
        assert_eq!(days_between("2024-02-28", "2024-03-01"), Some(2), "leap year");
    }
}
