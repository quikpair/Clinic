//! Bill totals, discounts, payments and earlier dues (today's rules: Clinic-Backend/docs/billing.md).

use crate::money::Paise;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// One line on a bill.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub name: String,
    /// Price of one unit (one service, one tablet).
    pub unit_price: Paise,
    pub qty: i64,
    /// GST percent (0, 5, 12, 18…).
    pub gst_pct: i64,
    /// Medicines are sold at MRP, which already includes GST; services add GST on top.
    pub price_includes_gst: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineTotal {
    pub gross: Paise,
    pub discount: Paise,
    pub gst: Paise,
    pub total: Paise,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    pub lines: Vec<LineTotal>,
    pub subtotal: Paise,
    pub discount: Paise,
    pub gst: Paise,
    pub round_off: Paise,
    /// What the bill is for, rounded to the rupee.
    pub total: Paise,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BillError {
    #[error("a bill needs at least one line")]
    Empty,
    #[error("quantity must be at least 1 on {0}")]
    BadQty(String),
    #[error("discount above {max} % needs an administrator")]
    DiscountTooHigh { max: i64 },
    #[error("discount must be between 0 and 100 %")]
    BadDiscount,
    #[error("payment of {paid} is more than {due} due")]
    Overpaid { paid: Paise, due: Paise },
}

/// Work out a bill. `discount_pct` is spread over the lines, GST worked out after the discount.
pub fn totals(lines: &[Line], discount_pct: i64) -> Result<Totals, BillError> {
    if lines.is_empty() {
        return Err(BillError::Empty);
    }
    if !(0..=100).contains(&discount_pct) {
        return Err(BillError::BadDiscount);
    }
    let mut out = Totals::default();
    let mut before_round = Paise::ZERO;
    for l in lines {
        if l.qty < 1 {
            return Err(BillError::BadQty(l.name.clone()));
        }
        let gross = l.unit_price * l.qty;
        let discount = gross.percent(discount_pct);
        let net = gross - discount;
        let (gst, total) = if l.price_includes_gst {
            (net.ratio(l.gst_pct, 100 + l.gst_pct), net)
        } else {
            let g = net.percent(l.gst_pct);
            (g, net + g)
        };
        out.subtotal += gross;
        out.discount += discount;
        out.gst += gst;
        before_round += total;
        out.lines.push(LineTotal { gross, discount, gst, total });
    }
    out.total = before_round.round_rupee();
    out.round_off = out.total - before_round;
    Ok(out)
}

/// Non-administrators may give up to `max_pct` discount (organisation setting, default 20 %).
pub fn check_discount(discount_pct: i64, max_pct: i64, is_admin: bool) -> Result<(), BillError> {
    if !(0..=100).contains(&discount_pct) {
        return Err(BillError::BadDiscount);
    }
    if !is_admin && discount_pct > max_pct {
        return Err(BillError::DiscountTooHigh { max: max_pct });
    }
    Ok(())
}

/// An open invoice with money still due.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Due {
    pub invoice_id: String,
    /// Clinic day the invoice belongs to, `YYYY-MM-DD`; older invoices are paid first.
    pub visit_date: String,
    pub balance: Paise,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allocation {
    pub invoice_id: String,
    pub amount: Paise,
}

/// Spread one payment over open invoices, oldest first. No overpayment (there is no wallet).
pub fn allocate(amount: Paise, dues: &[Due]) -> Result<Vec<Allocation>, BillError> {
    let due: Paise = dues.iter().map(|d| d.balance).sum();
    if amount > due {
        return Err(BillError::Overpaid { paid: amount, due });
    }
    let mut sorted: Vec<&Due> = dues.iter().filter(|d| d.balance > Paise::ZERO).collect();
    sorted.sort_by(|a, b| a.visit_date.cmp(&b.visit_date).then(a.invoice_id.cmp(&b.invoice_id)));
    let mut left = amount;
    let mut out = Vec::new();
    for d in sorted {
        if left.is_zero() {
            break;
        }
        let take = if d.balance < left { d.balance } else { left };
        out.push(Allocation { invoice_id: d.invoice_id.clone(), amount: take });
        left -= take;
    }
    Ok(out)
}

/// Change to give back for cash. `None` when the cash given is short.
pub fn change(tendered: Paise, to_collect: Paise) -> Option<Paise> {
    (tendered >= to_collect).then(|| tendered - to_collect)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Cash,
    Upi,
    Card,
    /// Bank transfer (NEFT / RTGS / cheque): insurance and company accounts pay this way.
    Bank,
    /// Paid by the patient on a payment link; written down when the gateway confirms it, never by hand.
    Online,
    /// Charged to the patient's account, paid later.
    Credit,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Cash => "cash",
            Method::Upi => "upi",
            Method::Card => "card",
            Method::Bank => "bank",
            Method::Online => "online",
            Method::Credit => "credit",
        }
    }
    /// Card, UPI and bank need a reference (slip, UTR or transfer no.).
    pub fn needs_reference(self) -> bool {
        matches!(self, Method::Upi | Method::Card | Method::Bank | Method::Online)
    }
}

/// A health package's price shared across its services in proportion to their list prices (`weights`, already
/// times quantity), so revenue by service stays right. Rounded down; what is left over goes to the largest line.
/// With no list prices at all, shared equally.
pub fn split_price(price: i64, weights: &[i64]) -> Vec<i64> {
    if weights.is_empty() {
        return Vec::new();
    }
    let total: i64 = weights.iter().map(|w| (*w).max(0)).sum();
    let mut out: Vec<i64> = if total == 0 {
        vec![price / weights.len() as i64; weights.len()]
    } else {
        weights.iter().map(|w| (price as i128 * (*w).max(0) as i128 / total as i128) as i64).collect()
    };
    let left = price - out.iter().sum::<i64>();
    let biggest = (0..weights.len()).max_by_key(|&i| (weights[i], i)).unwrap_or(0);
    out[biggest] += left;
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn package_price_shared_by_list_price() {
        let v = split_price(149_900, &[30_000, 30_000, 60_000, 45_000, 65_000]);
        assert_eq!(v.iter().sum::<i64>(), 149_900);
        assert_eq!(v, vec![19_552, 19_552, 39_104, 29_328, 42_364]);
        assert_eq!(split_price(1_000, &[0, 0, 0]), vec![333, 333, 334]);
        assert!(split_price(1_000, &[]).is_empty());
    }
    use super::*;

    fn svc(name: &str, rupees: i64, gst: i64) -> Line {
        Line { name: name.into(), unit_price: Paise::rupees(rupees), qty: 1, gst_pct: gst, price_includes_gst: false }
    }

    #[test]
    fn reception_bill_matches_mockup() {
        // Consultation ₹300 + ECG ₹250, no GST → ₹550.
        let t = totals(&[svc("Consultation", 300, 0), svc("ECG", 250, 0)], 0).unwrap();
        assert_eq!(t.total, Paise::rupees(550));
        assert_eq!(t.round_off, Paise::ZERO);
    }

    #[test]
    fn gst_on_top_and_discount() {
        // Certificate ₹200 + 18 % = ₹236; with 10 % off: 180 + 32.40 = 212.40 → ₹212.
        let t = totals(&[svc("Medical certificate", 200, 18)], 10).unwrap();
        assert_eq!(t.discount, Paise::rupees(20));
        assert_eq!(t.gst, Paise(32_40));
        assert_eq!(t.total, Paise::rupees(212));
        assert_eq!(t.round_off, Paise(-40));
    }

    #[test]
    fn pharmacy_mrp_includes_gst() {
        // 30 tablets × ₹9.85 at 12 % inside MRP = ₹295.50; GST part = 295.50 × 12/112 = 31.66.
        let l = Line { name: "Telmisartan".into(), unit_price: Paise(985), qty: 30, gst_pct: 12, price_includes_gst: true };
        let t = totals(&[l], 0).unwrap();
        assert_eq!(t.subtotal, Paise(29_550));
        assert_eq!(t.gst, Paise(3_166));
        assert_eq!(t.total, Paise(29_600));
    }

    #[test]
    fn rejects_bad_bills() {
        assert_eq!(totals(&[], 0), Err(BillError::Empty));
        let mut l = svc("X", 10, 0);
        l.qty = 0;
        assert!(matches!(totals(&[l], 0), Err(BillError::BadQty(_))));
        assert_eq!(check_discount(25, 20, false), Err(BillError::DiscountTooHigh { max: 20 }));
        assert!(check_discount(25, 20, true).is_ok());
    }

    #[test]
    fn pays_oldest_first() {
        let dues = vec![
            Due { invoice_id: "b2".into(), visit_date: "2026-12-22".into(), balance: Paise::rupees(550) },
            Due { invoice_id: "b1".into(), visit_date: "2026-12-14".into(), balance: Paise::rupees(1150) },
        ];
        let a = allocate(Paise::rupees(1300), &dues).unwrap();
        assert_eq!(a[0], Allocation { invoice_id: "b1".into(), amount: Paise::rupees(1150) });
        assert_eq!(a[1], Allocation { invoice_id: "b2".into(), amount: Paise::rupees(150) });
        assert!(allocate(Paise::rupees(2000), &dues).is_err());
        assert_eq!(change(Paise::rupees(2000), Paise::rupees(1350)), Some(Paise::rupees(650)));
        assert_eq!(change(Paise::rupees(1000), Paise::rupees(1350)), None);
    }
}
