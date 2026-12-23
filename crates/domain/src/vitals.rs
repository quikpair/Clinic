//! Vital signs (today's `observations`, FHIR Observation category vital-signs): LOINC codes, UCUM units, what is
//! possible (refused outside) and what is usual (flagged High or Low). Numbers are whole tenths to keep f64 out:
//! 37.5 °C is 375. Temperature is typed and kept in °F, as Indian clinics write it ([`f_to_c`] for FHIR).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vital {
    BpSystolic,
    BpDiastolic,
    Pulse,
    TemperatureF,
    Spo2,
    RespRate,
    WeightKg,
    HeightCm,
    Bmi,
    Glucose,
}

pub struct Spec {
    pub code: &'static str,
    pub loinc: &'static str,
    pub unit: &'static str,
    pub label: &'static str,
    /// Refused outside (typing mistakes), in tenths.
    pub possible: (i64, i64),
    /// Flagged outside, in tenths; None: no usual range (weight, height).
    pub usual: Option<(i64, i64)>,
}

impl Vital {
    pub const ALL: [Vital; 10] = [
        Vital::BpSystolic,
        Vital::BpDiastolic,
        Vital::Pulse,
        Vital::TemperatureF,
        Vital::Spo2,
        Vital::RespRate,
        Vital::WeightKg,
        Vital::HeightCm,
        Vital::Bmi,
        Vital::Glucose,
    ];

    pub fn spec(self) -> Spec {
        let s = |code, loinc, unit, label, possible, usual| Spec { code, loinc, unit, label, possible, usual };
        match self {
            Vital::BpSystolic => s("bp_systolic", "8480-6", "mm[Hg]", "BP systolic", (500, 3000), Some((900, 1390))),
            Vital::BpDiastolic => s("bp_diastolic", "8462-4", "mm[Hg]", "BP diastolic", (300, 2000), Some((600, 890))),
            Vital::Pulse => s("pulse", "8867-4", "/min", "Pulse", (200, 2500), Some((600, 1000))),
            Vital::TemperatureF => s("temperature", "8310-5", "[degF]", "Temperature", (900, 1100), Some((970, 1004))),
            Vital::Spo2 => s("spo2", "59408-5", "%", "SpO2", (500, 1000), Some((950, 1000))),
            Vital::RespRate => s("resp_rate", "9279-1", "/min", "Breathing rate", (40, 800), Some((120, 200))),
            Vital::WeightKg => s("weight", "29463-7", "kg", "Weight", (5, 3000), None),
            Vital::HeightCm => s("height", "8302-2", "cm", "Height", (300, 2500), None),
            Vital::Bmi => s("bmi", "39156-5", "kg/m2", "BMI", (50, 1000), Some((185, 249))),
            Vital::Glucose => s("glucose", "2339-0", "mg/dL", "Blood sugar", (100, 9000), Some((700, 1400))),
        }
    }

    pub fn parse(code: &str) -> Option<Vital> {
        Vital::ALL.into_iter().find(|v| v.spec().code == code)
    }
}

/// H (high), L (low) or N, as FHIR interpretation codes.
pub fn interpret(v: Vital, tenths: i64) -> &'static str {
    match v.spec().usual {
        Some((lo, _)) if tenths < lo => "L",
        Some((_, hi)) if tenths > hi => "H",
        _ => "N",
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Impossible {
    pub label: &'static str,
}

impl std::fmt::Display for Impossible {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} looks wrong. Please check it.", self.label)
    }
}

/// Is the number possible at all? (Refuses typing mistakes like BP 1200.)
pub fn check(v: Vital, tenths: i64) -> Result<(), Impossible> {
    let (lo, hi) = v.spec().possible;
    if (lo..=hi).contains(&tenths) { Ok(()) } else { Err(Impossible { label: v.spec().label }) }
}

/// BMI in tenths from weight (tenths of kg) and height (tenths of cm), rounded.
pub fn bmi(weight_tenths: i64, height_tenths: i64) -> Option<i64> {
    if height_tenths <= 0 || weight_tenths <= 0 {
        return None;
    }
    // kg / m² = (w/10) / (h/1000)² = w * 100_000 / h²; ×10 for tenths.
    let num = weight_tenths * 1_000_000;
    let den = height_tenths * height_tenths;
    Some((num + den / 2) / den)
}

/// °F tenths to °C tenths, rounded.
pub fn f_to_c(f_tenths: i64) -> i64 {
    let x = (f_tenths - 320) * 5;
    if x >= 0 { (x + 4) / 9 } else { (x - 4) / 9 }
}

/// "98.6" → 986; "120" → 1200. At most one decimal place.
pub fn parse_tenths(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if frac.len() > 1 || whole.is_empty() || !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let w: i64 = whole.parse().ok()?;
    let f: i64 = if frac.is_empty() { 0 } else { frac.parse().ok()? };
    Some(w * 10 + f)
}

/// 986 → "98.6", 1200 → "120".
pub fn show_tenths(t: i64) -> String {
    if t % 10 == 0 { (t / 10).to_string() } else { format!("{}.{}", t / 10, (t % 10).abs()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_and_numbers() {
        assert_eq!(parse_tenths("98.6"), Some(986));
        assert_eq!(parse_tenths("120"), Some(1200));
        assert_eq!(parse_tenths("98.65"), None);
        assert_eq!(parse_tenths("abc"), None);
        assert_eq!(show_tenths(986), "98.6");
        assert_eq!(show_tenths(1200), "120");
        assert_eq!(interpret(Vital::BpSystolic, 1500), "H");
        assert_eq!(interpret(Vital::Spo2, 920), "L");
        assert_eq!(interpret(Vital::Pulse, 780), "N");
        assert_eq!(interpret(Vital::TemperatureF, 1012), "H");
        assert!(check(Vital::BpSystolic, 12000).is_err());
        assert!(check(Vital::TemperatureF, 986).is_ok());
        assert_eq!(bmi(620, 1580), Some(248));
        assert_eq!(f_to_c(986), 370);
        assert_eq!(f_to_c(1012), 384);
        assert_eq!(Vital::parse("spo2"), Some(Vital::Spo2));
    }
}
