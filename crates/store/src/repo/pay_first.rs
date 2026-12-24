//! Pay first (mock-up docs/mockups/pay-first.html, port step 14b): the rules, the check before a step, and letting a
//! patient go ahead without paying.

use super::lab::{V, insert};
use crate::db::{Tx, now_ms};
use crate::{Result, StoreError};
use clinicflow_domain::encounter::EncounterStatus;
use clinicflow_domain::pay_first::{NOT_PAID, STAGES, needed};
use clinicflow_domain::{Paise, new_id};
use std::collections::BTreeMap;

fn key(stage: &str, clinic_id: &str) -> String {
    if clinic_id.is_empty() { format!("pay_first.{stage}") } else { format!("pay_first.{stage}.{clinic_id}") }
}

/// stage → "yes" | "no" | "" (as the company), as chosen for the company (`clinic_id` empty) or one clinic.
pub async fn rules(tx: &mut Tx, clinic_id: &str) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (stage, _) in STAGES {
        out.insert(stage.to_string(), tx.setting(&key(stage, clinic_id)).await?.unwrap_or_default());
    }
    Ok(out)
}

pub async fn set_rules(tx: &mut Tx, clinic_id: &str, rules: &BTreeMap<String, String>) -> Result<()> {
    for (stage, v) in rules {
        if !STAGES.iter().any(|(s, _)| s == stage) || !["yes", "no", ""].contains(&v.as_str()) {
            return Err(StoreError::Invalid("Choose pay first or pay later".into()));
        }
        let key = key(stage, clinic_id);
        if tx.setting(&key).await?.unwrap_or_default() != *v {
            tx.set_setting(&key, v).await?;
        }
    }
    Ok(())
}

pub(crate) async fn on(tx: &mut Tx, stage: &str, clinic_id: &str) -> Result<bool> {
    let company = tx.setting(&key(stage, "")).await?;
    let clinic = tx.setting(&key(stage, clinic_id)).await?;
    Ok(needed(clinic.as_deref(), company.as_deref()))
}

/// What the patient still has to pay on a bill. Nothing when an insurance or company account pays it.
async fn due(tx: &mut Tx, invoice_id: &str) -> Result<i64> {
    let q = tx.sql("SELECT status, balance, credit_account_id FROM invoices WHERE id = ? AND deleted_at IS NULL");
    let bill: Option<(String, i64, Option<String>)> = sqlx::query_as(&q).bind(invoice_id).fetch_optional(&mut *tx.tx).await?;
    Ok(match bill {
        Some((status, _, None)) if status == "draft" => {
            let q = tx.sql("SELECT CAST(COALESCE(SUM(quantity * unit_price * (100 + tax_rate)), 0) AS BIGINT) FROM invoice_items WHERE invoice_id = ? AND deleted_at IS NULL");
            let hundredths: i64 = sqlx::query_scalar(&q).bind(invoice_id).fetch_one(&mut *tx.tx).await?;
            // Whole rupees, like every bill.
            (hundredths + 5_000) / 10_000 * 100
        }
        Some((status, balance, None)) if status != "void" => balance.max(0),
        _ => 0,
    })
}

struct Subject {
    clinic_id: String,
    patient_id: Option<String>,
    invoice_id: Option<String>,
}

async fn subject(tx: &mut Tx, stage: &str, id: &str) -> Result<Subject> {
    let q = match stage {
        "visit" => {
            "SELECT e.clinic_id, e.patient_id, (SELECT MIN(i.id) FROM invoices i WHERE i.encounter_id = e.id AND i.source_module IN ('reception', 'booking') \
             AND i.status <> 'void' AND i.deleted_at IS NULL) FROM encounters e WHERE e.id = ?"
        }
        "lab_sample" | "lab_report" => "SELECT clinic_id, patient_id, invoice_id FROM lab_orders WHERE id = ?",
        "scan_start" | "scan_report" => {
            "SELECT o.clinic_id, o.patient_id, o.invoice_id FROM scan_exams e JOIN scan_orders o ON o.id = e.scan_order_id WHERE e.id = ?"
        }
        _ => return Err(StoreError::Invalid("Nothing to wait for here".into())),
    };
    let row: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(&tx.sql(q)).bind(id).fetch_optional(&mut *tx.tx).await?;
    let (clinic_id, patient_id, invoice_id) = row.ok_or(StoreError::NotFound)?;
    Ok(Subject { clinic_id, patient_id, invoice_id })
}

fn refused(due: i64) -> StoreError {
    StoreError::Conflict(format!("{} {NOT_PAID}", Paise(due)))
}

/// Refuse the step when its bill must be paid first, is not, and nobody let the patient go ahead.
pub(crate) async fn check(tx: &mut Tx, stage: &str, id: &str) -> Result<()> {
    let s = subject(tx, stage, id).await?;
    if !on(tx, stage, &s.clinic_id).await? {
        return Ok(());
    }
    let due = match &s.invoice_id {
        Some(i) => due(tx, i).await?,
        None => 0,
    };
    if due == 0 {
        return Ok(());
    }
    let q = tx.sql("SELECT CAST(COUNT(*) AS BIGINT) FROM pay_first_waivers WHERE subject_id = ? AND stage = ? AND deleted_at IS NULL");
    let let_go: i64 = sqlx::query_scalar(&q).bind(id).bind(stage).fetch_one(&mut *tx.tx).await?;
    if let_go > 0 { Ok(()) } else { Err(refused(due)) }
}

/// The medicines counter: the sale is being made now, so what is left to pay is known.
pub(crate) async fn check_sale(tx: &mut Tx, clinic_id: &str, left: i64) -> Result<()> {
    if left > 0 && on(tx, "medicines", clinic_id).await? { Err(refused(left)) } else { Ok(()) }
}

/// A visit just checked in as waiting to pay: with nothing to pay it does not wait.
pub(crate) async fn owes(tx: &mut Tx, encounter_id: &str) -> Result<bool> {
    Ok(match subject(tx, "visit", encounter_id).await?.invoice_id {
        Some(i) => due(tx, &i).await? > 0,
        None => false,
    })
}

/// Someone allowed to lets the patient go ahead without paying.
pub async fn allow(tx: &mut Tx, stage: &str, id: &str, reason: &str, user_id: &str) -> Result<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(StoreError::Invalid("Say why they may go ahead".into()));
    }
    let s = subject(tx, stage, id).await?;
    let due = match &s.invoice_id {
        Some(i) => due(tx, i).await?,
        None => 0,
    };
    insert(
        tx,
        "pay_first_waivers",
        &new_id(),
        &[
            ("stage", V::T(Some(stage))),
            ("subject_id", V::T(Some(id))),
            ("clinic_id", V::T(Some(&s.clinic_id))),
            ("patient_id", V::T(s.patient_id.as_deref())),
            ("amount_due", V::N(Some(due))),
            ("reason", V::T(Some(reason))),
            ("allowed_by", V::T(Some(user_id))),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    if stage == "visit" {
        let status: Option<String> = sqlx::query_scalar(&tx.sql("SELECT status FROM encounters WHERE id = ?")).bind(id).fetch_optional(&mut *tx.tx).await?;
        if status.as_deref() != Some(EncounterStatus::Planned.as_str()) {
            return Err(StoreError::Conflict("This visit is not waiting to pay".into()));
        }
        super::encounters::set_status(tx, id, EncounterStatus::Arrived, Some(user_id)).await?;
    }
    Ok(())
}
