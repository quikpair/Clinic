//! The prescription as a patient gets it: the words for a dose, and the paper as an A5 PDF (mock-up
//! docs/mockups/prescription-print.html).

use crate::pdf::{MARGIN, Pdf, WIDTH, encode, width, wrap};

/// "1-0-1" as a patient reads it.
pub fn dose_words(f: &str) -> String {
    let n: Vec<&str> = f.split('-').map(str::trim).collect();
    let [a, b, c] = n[..] else { return f.to_owned() };
    let parts: Vec<String> =
        [(a, "morning"), (b, "noon"), (c, "night")].iter().filter(|(n, _)| *n != "0" && !n.is_empty()).map(|(n, w)| format!("{n} {w}")).collect();
    if parts.is_empty() { "When needed".into() } else { parts.join(", ") }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub medicine: String,
    pub frequency: String,
    pub days: Option<i64>,
    pub instructions: String,
}

/// Everything on the paper; what is empty is left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Paper {
    pub clinic: String,
    pub address: String,
    pub phone: String,
    pub doctor: String,
    /// "MBBS, General medicine".
    pub skills: String,
    pub registration: String,
    pub patient: String,
    /// "58 years, male".
    pub about: String,
    pub mrn: String,
    /// "24 Dec 2026".
    pub date: String,
    pub allergies: String,
    pub complaint: String,
    pub diagnosis: String,
    pub medicines: Vec<Line>,
    pub plan: String,
    pub advice: String,
    pub follow_up: String,
}

impl Paper {
    /// The paper as a PDF, or the first letter that it cannot show.
    pub fn pdf(&self) -> Result<Vec<u8>, char> {
        let own = [
            &self.clinic,
            &self.address,
            &self.phone,
            &self.doctor,
            &self.skills,
            &self.registration,
            &self.patient,
            &self.about,
            &self.mrn,
            &self.date,
            &self.allergies,
            &self.complaint,
            &self.diagnosis,
            &self.plan,
            &self.advice,
            &self.follow_up,
        ];
        for s in own.into_iter().chain(self.medicines.iter().flat_map(|m| [&m.medicine, &m.frequency, &m.instructions])) {
            encode(s)?;
        }
        let (left, right) = (MARGIN, WIDTH - MARGIN);
        let half = (right - left) / 2.0 - 8.0;
        let mut p = Pdf::new(&format!("Prescription, {}, {}", self.patient, self.date));
        p.running = format!("{}, {}, {}", self.patient, self.mrn, self.date);

        // The clinic on the left, the doctor on the right.
        let top = p.y;
        p.block(left, 14.0, true, half, &self.clinic);
        p.block(left, 8.5, false, half, &self.address);
        if !self.phone.is_empty() {
            p.block(left, 8.5, false, half, &format!("Phone {}", self.phone));
        }
        let clinic_end = p.y;
        p.y = top;
        let registration = if self.registration.is_empty() { String::new() } else { format!("Reg. no. {}", self.registration) };
        for (size, bold, s) in [(11.0, true, &self.doctor), (8.5, false, &self.skills), (8.5, false, &registration)] {
            for l in wrap(s, size, bold, half) {
                p.text_right(right, size, bold, &l);
                p.y += size * 1.4;
            }
        }
        p.y = p.y.max(clinic_end) + 6.0;
        p.rule();
        p.y += 7.0;

        // Who it is for.
        let when = format!("{}   {}", self.mrn, self.date);
        p.text_right(right, 9.0, false, &when);
        let room = right - left - width(&when, 9.0, false) - 12.0;
        p.block(left, 10.0, true, room, &self.patient);
        p.block(left, 9.0, false, right - left, &self.about);
        p.y += 4.0;
        p.rule();
        p.y += 8.0;

        labelled(&mut p, "Allergies", &self.allergies);
        labelled(&mut p, "Complaint", &self.complaint);
        labelled(&mut p, "Diagnosis", &self.diagnosis);

        if !self.medicines.is_empty() {
            p.y += 4.0;
            let cols = [(left, 138.0), (left + 146.0, 92.0), (left + 246.0, 26.0), (left + 280.0, right - left - 280.0)];
            p.room(40.0);
            for ((x, _), h) in cols.iter().zip(["Medicine", "How much", "Days", "Instructions"]) {
                p.text(*x, 8.0, true, h);
            }
            p.y += 13.0;
            for (i, m) in self.medicines.iter().enumerate() {
                let days = m.days.filter(|d| *d > 0).map(|d| d.to_string()).unwrap_or_default();
                // Each dose on its own line, so "1" never stands apart from "night".
                let dose = dose_words(&m.frequency).replace(", ", ",\n");
                let cells = [format!("{}. {}", i + 1, m.medicine), dose, days, m.instructions.clone()];
                let cells: Vec<Vec<String>> = cells.iter().zip(cols).enumerate().map(|(n, (s, (_, w)))| wrap(s, 9.5, n == 0, w)).collect();
                let height = cells.iter().map(Vec::len).max().unwrap_or(1) as f32 * 13.0;
                p.room(height + 8.0);
                p.rule();
                p.y += 4.0;
                let y = p.y;
                for (n, (cell, (x, _))) in cells.iter().zip(cols).enumerate() {
                    p.y = y;
                    for l in cell {
                        p.text(x, 9.5, n == 0, l);
                        p.y += 13.0;
                    }
                }
                p.y = y + height + 3.0;
            }
            p.rule();
            p.y += 8.0;
        }

        labelled(&mut p, "Plan", &self.plan);
        labelled(&mut p, "Advice", &self.advice);
        labelled(&mut p, "Come back on", &self.follow_up);

        p.room(58.0);
        p.y += 36.0;
        p.text_right(right, 10.0, true, &self.doctor);
        Ok(p.finish())
    }
}

/// "Advice" in bold, and the text beside it, wrapped under itself.
fn labelled(p: &mut Pdf, label: &str, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let x = MARGIN + 74.0;
    p.room(13.0);
    p.text(MARGIN, 9.5, true, label);
    p.block(x, 9.5, false, WIDTH - MARGIN - x, text);
    p.y += 3.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doses() {
        assert_eq!(dose_words("1-0-1"), "1 morning, 1 night");
        assert_eq!(dose_words("0-0-0"), "When needed");
        assert_eq!(dose_words("Once a week"), "Once a week");
    }

    fn paper() -> Paper {
        Paper {
            clinic: "Al Shifa Clinic".into(),
            address: "Hospital Road, Perinthalmanna, Kerala, 679322".into(),
            phone: "+91 95444 46002".into(),
            doctor: "Dr. Anu Mathew".into(),
            skills: "MBBS, MD, General medicine".into(),
            registration: "45821 (TCMC)".into(),
            patient: "Joseph Varghese".into(),
            about: "58 years, male".into(),
            mrn: "PMN-000012".into(),
            date: "24 Dec 2026".into(),
            allergies: "Penicillin".into(),
            complaint: "Fever and cough for 3 days".into(),
            diagnosis: "Viral fever".into(),
            medicines: vec![
                Line { medicine: "Paracetamol 650 mg (Dolo)".into(), frequency: "1-1-1".into(), days: Some(3), instructions: "After food".into() },
                Line {
                    medicine: "Cetirizine 10 mg".into(),
                    frequency: "0-0-1".into(),
                    days: Some(5),
                    instructions: "At bedtime; do not drive after it".into(),
                },
            ],
            plan: String::new(),
            advice: "Drink plenty of water.\nCome back if the fever stays more than 3 days.".into(),
            follow_up: "Mon 28 Dec".into(),
        }
    }

    #[test]
    fn as_pdf() {
        let f = String::from_utf8(paper().pdf().unwrap()).unwrap();
        // To look at: CF_PDF_OUT=/some/folder cargo test -p clinicflow-domain as_pdf
        if let Ok(d) = std::env::var("CF_PDF_OUT") {
            std::fs::write(format!("{d}/prescription.pdf"), &f).unwrap();
        }
        for s in ["(1. Paracetamol", "\\(Dolo\\)", "(1 morning,)", "(1 noon,)", "(1 night)", "(Penicillin)", "(Come back on)", "/Count 1"] {
            assert!(f.contains(s), "{s}");
        }
        assert!(!f.contains("(Plan)"), "empty lines are left out");
    }

    #[test]
    fn long_and_foreign() {
        let mut p = paper();
        p.medicines = (0..40).map(|i| Line { medicine: format!("Medicine {i}"), frequency: "1-0-1".into(), ..Default::default() }).collect();
        let f = String::from_utf8(p.pdf().unwrap()).unwrap();
        assert!(!f.contains("/Count 1 "), "more than one page");
        assert!(f.contains("(Joseph Varghese, PMN-000012, 24 Dec 2026, page 2)") && f.contains("(40. Medicine 39)"));
        p.advice = "വെള്ളം".into();
        assert_eq!(p.pdf(), Err('വ'), "refused, never printed with letters missing");
    }
}
