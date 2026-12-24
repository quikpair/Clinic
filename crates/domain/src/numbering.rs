//! Human numbers (MRN, invoice no., token) from per-device series, never database sequences, so two offline devices
//! never hand out the same number (doc 03 §5). Decision D-4: reserved blocks keep printed numbers short.
//!
//! Formats are today's ClinicFlow templates (`number_sequences` + `numbering.*` settings): `{SEQ:n}`, `{YYYY}`,
//! `{YY}`, `{MM}`, `{DD}`, `{ORG}`, `{CLINIC}`.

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

/// How often a series starts again at 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reset {
    Never,
    Yearly,
    Monthly,
    Daily,
}

impl Reset {
    /// The `period` key of a series for a day `YYYY-MM-DD`.
    pub fn period(self, day: &str) -> String {
        match self {
            Reset::Never => String::new(),
            Reset::Yearly => day.get(..4).unwrap_or_default().to_owned(),
            Reset::Monthly => day.get(..7).unwrap_or_default().to_owned(),
            Reset::Daily => day.to_owned(),
        }
    }
}

/// One of today's series: its key, default template, whether it counts per clinic, and its reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Series {
    pub key: &'static str,
    pub template: &'static str,
    pub per_clinic: bool,
    pub reset: Reset,
}

pub const MRN: Series = Series { key: "mrn", template: "{ORG}-{SEQ:6}", per_clinic: false, reset: Reset::Never };
pub const ENCOUNTER: Series = Series { key: "encounter", template: "{CLINIC}/V/{YY}{MM}{DD}/{SEQ:3}", per_clinic: true, reset: Reset::Daily };
pub const PRESCRIPTION: Series = Series { key: "prescription", template: "{CLINIC}/RX/{YY}{MM}/{SEQ:4}", per_clinic: true, reset: Reset::Monthly };
pub const CERTIFICATE: Series = Series { key: "certificate", template: "{CLINIC}/MC/{YY}/{SEQ:4}", per_clinic: true, reset: Reset::Yearly };
pub const INVOICE: Series = Series { key: "invoice", template: "{CLINIC}/INV/{YY}{MM}/{SEQ:5}", per_clinic: true, reset: Reset::Monthly };
pub const RECEIPT: Series = Series { key: "receipt", template: "{CLINIC}/RC/{YY}{MM}/{SEQ:5}", per_clinic: true, reset: Reset::Monthly };
pub const APPOINTMENT: Series = Series { key: "appointment", template: "APT-{SEQ:6}", per_clinic: false, reset: Reset::Never };
pub const LAB_ORDER: Series = Series { key: "lab_order", template: "{CLINIC}/LAB/{YY}{MM}{DD}/{SEQ:3}", per_clinic: true, reset: Reset::Daily };
/// Also the barcode on the sample tube.
pub const ACCESSION: Series = Series { key: "accession", template: "{CLINIC}{YY}{MM}{DD}{SEQ:4}", per_clinic: true, reset: Reset::Daily };
pub const SCAN_ORDER: Series = Series { key: "scan_order", template: "{CLINIC}/RAD/{YY}{MM}{DD}/{SEQ:3}", per_clinic: true, reset: Reset::Daily };
/// One scan: on the slip's barcode and the DICOM accession number (at most 16 characters).
pub const SCAN_EXAM: Series = Series { key: "scan_exam", template: "{CLINIC}R{YY}{MM}{DD}{SEQ:3}", per_clinic: true, reset: Reset::Daily };
pub const REFUND: Series = Series { key: "refund", template: "{CLINIC}/RF/{YY}{MM}/{SEQ:4}", per_clinic: true, reset: Reset::Monthly };
pub const GOODS_RECEIPT: Series = Series { key: "goods_receipt", template: "{CLINIC}/GRN/{YY}{MM}/{SEQ:4}", per_clinic: true, reset: Reset::Monthly };
pub const PAYOUT: Series = Series { key: "payout", template: "{ORG}/PO/{YY}{MM}/{SEQ:4}", per_clinic: false, reset: Reset::Monthly };
pub const SALE_RETURN: Series = Series { key: "sale_return", template: "{CLINIC}/SR/{YY}{MM}/{SEQ:4}", per_clinic: true, reset: Reset::Monthly };
pub const PURCHASE_ORDER: Series = Series { key: "purchase_order", template: "{CLINIC}/PUR/{YY}{MM}/{SEQ:4}", per_clinic: true, reset: Reset::Monthly };
pub const STOCK_TRANSFER: Series = Series { key: "stock_transfer", template: "{ORG}/TRF/{YY}{MM}/{SEQ:4}", per_clinic: false, reset: Reset::Monthly };
pub const SALE: Series = Series { key: "sale", template: "{CLINIC}/S/{YY}{MM}{DD}/{SEQ:4}", per_clinic: true, reset: Reset::Daily };

/// Fill a template. `day` is `YYYY-MM-DD` in the clinic's time zone.
pub fn format(template: &str, seq: i64, day: &str, org: &str, clinic: &str) -> String {
    let (yyyy, mm, dd) = (day.get(..4).unwrap_or("0000"), day.get(5..7).unwrap_or("00"), day.get(8..10).unwrap_or("00"));
    let mut out = String::with_capacity(template.len() + 8);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let tag = &rest[start + 1..start + end];
        match tag {
            "YYYY" => out.push_str(yyyy),
            "YY" => out.push_str(&yyyy[2..]),
            "MM" => out.push_str(mm),
            "DD" => out.push_str(dd),
            "ORG" => out.push_str(org),
            "CLINIC" => out.push_str(clinic),
            t if t.starts_with("SEQ") => {
                let pad: usize = t.strip_prefix("SEQ:").and_then(|p| p.parse().ok()).unwrap_or(1);
                out.push_str(&format!("{seq:0pad$}"));
            }
            other => {
                out.push('{');
                out.push_str(other);
                out.push('}');
            }
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// The template a clinic PC uses (D-4): its code goes just before the counter, with the same separator, so numbers
/// made on two PCs while offline never clash: `{CLINIC}/INV/{YY}{MM}/{SEQ:5}` → `{CLINIC}/INV/{YY}{MM}/S1/{SEQ:5}`,
/// `{ORG}-{SEQ:6}` → `{ORG}-S1-{SEQ:6}`. A template that already says `{NODE}` keeps its own place for it.
pub fn with_node(template: &str, node: &str) -> String {
    if template.contains("{NODE}") {
        return template.replace("{NODE}", node);
    }
    match template.find("{SEQ") {
        Some(i) => {
            let sep = template[..i].chars().last().filter(|c| "/-._".contains(*c)).unwrap_or('/');
            format!("{}{node}{sep}{}", &template[..i], &template[i..])
        }
        None => format!("{template}/{node}"),
    }
}

/// Token like `AK-07`: the doctor's prefix (`practitioner_clinics.token_prefix`), then the day's number.
pub fn token(prefix: &str, n: i64, pad: usize) -> String {
    format!("{prefix}-{n:0pad$}")
}

/// Prefix when the doctor has none: their initials (without "Dr."), else `D`.
pub fn initials(name: &str) -> String {
    let s: String = name
        .split_whitespace()
        .filter(|w| !w.eq_ignore_ascii_case("dr.") && !w.eq_ignore_ascii_case("dr"))
        .filter_map(|w| w.chars().next())
        .filter(char::is_ascii_alphabetic)
        .take(2)
        .collect::<String>()
        .to_uppercase();
    if s.is_empty() { "D".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pc_code_goes_before_the_counter() {
        assert_eq!(with_node(INVOICE.template, "S1"), "{CLINIC}/INV/{YY}{MM}/S1/{SEQ:5}");
        assert_eq!(with_node(MRN.template, "S2"), "{ORG}-S2-{SEQ:6}");
        assert_eq!(with_node("B{SEQ:4}", "S1"), "BS1/{SEQ:4}");
        assert_eq!(with_node("{NODE}:{SEQ}", "S3"), "S3:{SEQ}");
        assert_eq!(format(&with_node(INVOICE.template, "S1"), 1, "2026-12-23", "ASC", "PMN"), "PMN/INV/2612/S1/00001");
    }

    #[test]
    fn blocks_run_out() {
        let mut b = Block { series: "mrn".into(), next: 10, last: 11 };
        assert_eq!(b.left(), 2);
        assert_eq!(b.take(), Some(10));
        assert_eq!(b.take(), Some(11));
        assert_eq!(b.take(), None);
    }

    #[test]
    fn todays_formats() {
        let d = "2026-12-22";
        assert_eq!(format(MRN.template, 245, d, "ASC", "PMN"), "ASC-000245");
        assert_eq!(format(INVOICE.template, 418, d, "ASC", "PMN"), "PMN/INV/2612/00418");
        assert_eq!(format(ENCOUNTER.template, 7, d, "ASC", "PMN"), "PMN/V/261222/007");
        assert_eq!(format(SALE.template, 3, d, "ASC", "PMN"), "PMN/S/261222/0003");
        assert_eq!(Reset::Monthly.period(d), "2026-12");
        assert_eq!(token("AK", 7, 2), "AK-07");
        assert_eq!(initials("Dr. Anu Mathew"), "AM");
        assert_eq!(initials(""), "D");
    }
}
