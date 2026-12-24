//! Which bills must be paid before the next step (mock-up docs/mockups/pay-first.html, port step 14b).

/// (key, what Settings says). Each can be set for the company and differently for one clinic.
pub const STAGES: [(&str, &str); 6] = [
    ("visit", "Before the patient sees the doctor"),
    ("lab_sample", "Before the lab takes a sample"),
    ("lab_report", "Before a lab report is given"),
    ("scan_start", "Before a scan starts"),
    ("scan_report", "Before a scan report is signed"),
    ("medicines", "Before medicines are handed over"),
];

/// Every refusal ends with this, so the screens know they can offer to go ahead.
pub const NOT_PAID: &str = "is not paid yet";

/// A clinic's own choice wins over the company's; without either, patients pay later.
pub fn needed(clinic: Option<&str>, company: Option<&str>) -> bool {
    match clinic {
        Some("yes") => true,
        Some("no") => false,
        _ => company == Some("yes"),
    }
}

#[cfg(test)]
mod tests {
    use super::needed;

    #[test]
    fn the_clinic_wins() {
        assert!(!needed(None, None));
        assert!(needed(None, Some("yes")) && needed(Some(""), Some("yes")) && needed(Some("yes"), None));
        assert!(!needed(Some("no"), Some("yes")));
    }
}
