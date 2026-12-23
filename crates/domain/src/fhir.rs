//! Small pieces of FHIR R4 JSON (today's `Domain/FHIR/R4/Mapper`), port step 9c. The tables stay the source of truth;
//! FHIR is only a view of them for other systems.

use serde_json::{Map, Value, json};

pub const LOINC: &str = "http://loinc.org";
pub const UCUM: &str = "http://unitsofmeasure.org";
pub const ICD10: &str = "http://hl7.org/fhir/sid/icd-10";
pub const SNOMED: &str = "http://snomed.info/sct";

/// Drop nulls, empty texts, empty objects and empty lists, at every depth: FHIR allows none of them.
pub fn clean(v: Value) -> Value {
    fn empty(v: &Value) -> bool {
        match v {
            Value::Null => true,
            Value::String(s) => s.trim().is_empty(),
            Value::Array(a) => a.is_empty(),
            Value::Object(o) => o.is_empty(),
            _ => false,
        }
    }
    match v {
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, clean(v))).filter(|(_, v)| !empty(v)).collect::<Map<_, _>>()),
        Value::Array(a) => Value::Array(a.into_iter().map(clean).filter(|v| !empty(v)).collect()),
        v => v,
    }
}

/// A coded value with its words. Without a code only the words are given.
pub fn concept(system: &str, code: Option<&str>, display: Option<&str>, text: Option<&str>) -> Value {
    let coding = code.map(|c| json!([{"system": system, "code": c, "display": display}]));
    json!({"coding": coding, "text": text})
}

pub fn reference(kind: &str, id: Option<&str>, display: Option<&str>) -> Value {
    id.map(|i| json!({"reference": format!("{kind}/{i}"), "display": display})).unwrap_or(Value::Null)
}

/// Unix milliseconds as a FHIR instant in UTC: `2026-12-23T04:30:00.000Z`.
pub fn instant(ms: i64) -> String {
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    // Days since 1970 to a calendar date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rest / 3_600_000, rest / 60_000 % 60, rest / 1_000 % 60, rest % 1_000)
}

/// A clinic-time booking (`2026-12-24T10:30`) with India's offset.
pub fn local(t: &str) -> Option<String> {
    (t.len() == 16).then(|| format!("{t}:00+05:30"))
}

/// A number kept as whole parts (tenths, thousandths) as the JSON decimal it reads as: 375 tenths is 37.5.
pub fn decimal(parts: i64, per: i64) -> Value {
    let digits = per.ilog10() as usize;
    let text =
        format!("{}{}.{:0digits$}", if parts < 0 { "-" } else { "" }, parts.unsigned_abs() / per.unsigned_abs(), parts.unsigned_abs() % per.unsigned_abs());
    let text = text.trim_end_matches('0').trim_end_matches('.');
    text.parse::<i64>().map(Value::from).or_else(|_| text.parse::<f64>().map(Value::from)).unwrap_or(Value::Null)
}

/// `_lastUpdated=ge2026-01-01` → (`>=`, Unix ms). A bare date is midnight in India; times need their offset or `Z`.
pub fn since(v: &str) -> Option<(&'static str, i64)> {
    let (op, rest) = match v.get(..2)? {
        "ge" => (">=", &v[2..]),
        "gt" => (">", &v[2..]),
        "le" => ("<=", &v[2..]),
        "lt" => ("<", &v[2..]),
        _ => return None,
    };
    let date = rest.get(..10)?;
    let days = crate::lab::days_between("1970-01-01", date)?;
    if rest.len() == 10 {
        return Some((op, days * 86_400_000 - 19_800_000));
    }
    let time = rest.get(10..)?.strip_prefix('T')?;
    let n = |s: &str| s.parse::<i64>().ok();
    let (h, m, s) = (n(time.get(..2)?)?, n(time.get(3..5)?)?, n(time.get(6..8)?)?);
    let tail = time.get(8..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match tail {
        "Z" => 0,
        t => {
            // A `+` in a web address arrives as a space.
            let sign = if t.starts_with('-') { -1 } else { 1 };
            sign * (n(t.get(1..3)?)? * 60 + n(t.get(4..6)?)?)
        }
    };
    Some((op, days * 86_400_000 + ((h * 60 + m - offset) * 60 + s) * 1000))
}

/// FHIR's error answer.
pub fn outcome(code: &str, text: &str) -> Value {
    json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": code, "diagnostics": text}]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_empty_is_left() {
        let v = clean(json!({"a": null, "b": "", "c": [], "d": {"e": null}, "f": [{"g": " "}, {"h": 1}], "i": false, "j": 0}));
        assert_eq!(v, json!({"f": [{"h": 1}], "i": false, "j": 0}));
        assert_eq!(clean(concept(LOINC, None, None, Some("Weight"))), json!({"text": "Weight"}));
        assert_eq!(clean(json!({"subject": reference("Patient", None, None)})), json!({}));
    }

    #[test]
    fn times_and_numbers() {
        assert_eq!(instant(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(instant(1_798_000_200_123), "2026-12-23T04:30:00.123Z");
        assert_eq!(instant(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(local("2026-12-24T10:30").as_deref(), Some("2026-12-24T10:30:00+05:30"));
        assert_eq!((decimal(375, 10), decimal(610, 10), decimal(650, 1000), decimal(-5, 10)), (json!(37.5), json!(61), json!(0.65), json!(-0.5)));
        assert_eq!(since("ge2026-12-23T10:00:00+05:30"), Some((">=", 1_798_000_200_000)));
        assert_eq!(since("ge2026-12-23T04:30:00.123Z"), Some((">=", 1_798_000_200_000)));
        assert_eq!(since("gt2026-12-23"), Some((">", 1_797_964_200_000)));
        assert_eq!((since("2026-12-23"), since("gexx"), since("")), (None, None, None));
    }
}
