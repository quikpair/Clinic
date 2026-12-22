//! Pharmacy: quantity from the prescription, batch picking (first expiry first out), strips.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// How often a medicine is taken: morning, noon, night (1-0-1 style).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dose {
    pub morning: u8,
    pub noon: u8,
    pub night: u8,
}

impl Dose {
    pub fn per_day(self) -> i64 {
        (self.morning + self.noon + self.night) as i64
    }
}

/// Units to give for a prescription line: dose per day × days, at least 1.
pub fn qty_for(dose: Dose, days: i64) -> i64 {
    (dose.per_day() * days.max(0)).max(1)
}

/// "3 strips + 5" for 35 tablets in strips of 10; "loose" below one strip.
pub fn strips(qty: i64, pack: i64) -> String {
    if pack <= 1 {
        return String::new();
    }
    let s = qty / pack;
    let r = qty % pack;
    match (s, r) {
        (0, _) => "loose".into(),
        (1, 0) => "1 strip".into(),
        (n, 0) => format!("{n} strips"),
        (1, r) => format!("1 strip + {r}"),
        (n, r) => format!("{n} strips + {r}"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub id: String,
    pub batch_no: String,
    /// `YYYY-MM-DD`
    pub expiry: String,
    pub on_hand: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub batch_id: String,
    pub batch_no: String,
    pub qty: i64,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StockError {
    #[error("only {have} in stock, {want} needed")]
    Short { have: i64, want: i64 },
}

/// First-expiry-first-out: take from the batch that expires first, skipping expired ones (`today` is `YYYY-MM-DD`).
pub fn fefo(batches: &[Batch], want: i64, today: &str) -> Result<Vec<Pick>, StockError> {
    let mut usable: Vec<&Batch> = batches.iter().filter(|b| b.on_hand > 0 && b.expiry.as_str() > today).collect();
    usable.sort_by(|a, b| a.expiry.cmp(&b.expiry).then(a.batch_no.cmp(&b.batch_no)));
    let have: i64 = usable.iter().map(|b| b.on_hand).sum();
    if have < want {
        return Err(StockError::Short { have, want });
    }
    let mut left = want;
    let mut picks = Vec::new();
    for b in usable {
        if left == 0 {
            break;
        }
        let q = b.on_hand.min(left);
        picks.push(Pick { batch_id: b.id.clone(), batch_no: b.batch_no.clone(), qty: q });
        left -= q;
    }
    Ok(picks)
}

/// Drug schedules that need a prescription on record before sale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Schedule {
    Otc,
    G,
    H,
    H1,
    X,
}

impl Schedule {
    pub fn needs_prescription(self) -> bool {
        matches!(self, Schedule::H | Schedule::H1 | Schedule::X)
    }
    /// H1 and X sales go into the register with prescriber and patient.
    pub fn needs_register(self) -> bool {
        matches!(self, Schedule::H1 | Schedule::X)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantity_and_strips() {
        assert_eq!(qty_for(Dose { morning: 1, noon: 0, night: 1 }, 30), 60);
        assert_eq!(qty_for(Dose::default(), 5), 1);
        assert_eq!(strips(30, 10), "3 strips");
        assert_eq!(strips(35, 10), "3 strips + 5");
        assert_eq!(strips(10, 15), "loose");
        assert_eq!(strips(15, 15), "1 strip");
        assert_eq!(strips(4, 1), "");
    }

    #[test]
    fn picks_first_expiry_skipping_expired() {
        let b = |id: &str, exp: &str, n| Batch { id: id.into(), batch_no: id.into(), expiry: exp.into(), on_hand: n };
        let batches = vec![b("late", "2028-01-31", 100), b("soon", "2027-03-31", 8), b("old", "2026-11-30", 50)];
        let p = fefo(&batches, 20, "2026-12-22").unwrap();
        assert_eq!(
            p,
            vec![Pick { batch_id: "soon".into(), batch_no: "soon".into(), qty: 8 }, Pick { batch_id: "late".into(), batch_no: "late".into(), qty: 12 },]
        );
        assert_eq!(fefo(&batches, 500, "2026-12-22"), Err(StockError::Short { have: 108, want: 500 }));
        assert!(Schedule::H1.needs_register() && !Schedule::Otc.needs_prescription());
    }
}
