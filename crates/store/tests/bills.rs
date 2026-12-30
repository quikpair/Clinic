//! Port step 7b: the billing back office on the demo clinic — the bills list, void (unpaid only, with a reason),
//! refunds (part, then all: Refunded; never more than paid), an insurance account's bill settled by bank transfer
//! (oldest first), who owes what, and the day's collections. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::billing::Method;
use clinicflow_store::repo::bills::{self, BillsQ, RefundIn};
use clinicflow_store::repo::{billing, demo, patient_messages, patient_record};
use clinicflow_store::{Db, today};

async fn fresh() -> (Db, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-bills-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();
    (db, dir)
}

fn bill_of(card: &billing::ReadyCard, account: Option<String>, payment: Option<billing::PaymentIn>) -> billing::CounterBill {
    billing::CounterBill {
        patient_id: card.patient_id.clone(),
        encounter_id: Some(card.encounter_id.clone()),
        invoice_id: Some(card.invoice_id.clone()),
        charges: card.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), quantity: c.quantity }).collect(),
        extra: vec![],
        packages: vec![],
        discount_pct: 0,
        credit_account_id: account,
        payment,
        collect_dues: false,
    }
}

fn cash() -> Option<billing::PaymentIn> {
    Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None })
}

#[tokio::test]
async fn void_refund_settle_and_collections() {
    let (db, dir) = fresh().await;
    let user: String = sqlx::query_scalar("SELECT id FROM users WHERE email = 'reception@demo'").fetch_one(db.pool()).await.unwrap();
    let ready = billing::ready_to_bill(&db, None).await.unwrap();
    let card = |name: &str| ready.iter().find(|r| r.patient_name == name).unwrap().clone();

    // Abdul pays ₹550 in cash; Joseph's bill is left unpaid; Lakshmi's goes to an insurance account.
    let account: String = sqlx::query_scalar("SELECT id FROM credit_accounts ORDER BY name LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let abdul = billing::counter_bill(&mut tx, &bill_of(&card("Abdul Salam"), None, cash()), &user, None, false, 20).await.unwrap();
    let joseph = billing::counter_bill(&mut tx, &bill_of(&card("Joseph Varghese"), None, None), &user, None, false, 20).await.unwrap();
    let lakshmi = billing::counter_bill(&mut tx, &bill_of(&card("Lakshmi Devi"), Some(account.clone()), None), &user, None, false, 20).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(abdul.total, 55_000);

    // Statements of account: what was billed is paid or still due, and an insurance bill is not the patient's to pay.
    let clinic: String = sqlx::query_scalar("SELECT id FROM clinics ORDER BY name LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let on_paper = async |name: &str| patient_record::statement(&db, &card(name).patient_id, &today(), &today(), &clinic).await.unwrap();
    let s = on_paper("Joseph Varghese").await;
    assert_eq!((s.billed, s.paid, s.due), (joseph.total, 0, joseph.total));
    assert!(!s.head.clinic.is_empty() && !s.bills[0].items.is_empty() && s.money.is_empty());
    let s = on_paper("Lakshmi Devi").await;
    assert_eq!((s.billed, s.due), (lakshmi.total, 0));
    assert!(s.bills[0].account.is_some());
    assert!(patient_record::statement(&db, &card("Lakshmi Devi").patient_id, "2026-02-01", "2026-01-01", &clinic).await.is_err());

    let list = bills::list(&db, &BillsQ { from: Some(today()), ..Default::default() }).await.unwrap();
    assert!(list.rows.iter().any(|r| r.id == joseph.invoice_id));
    let found = bills::list(&db, &BillsQ { q: "abdul".into(), ..Default::default() }).await.unwrap();
    assert!(found.rows.iter().all(|r| r.patient_name.as_deref() == Some("Abdul Salam")));
    let due = bills::list(&db, &BillsQ { status: "due".into(), ..Default::default() }).await.unwrap();
    assert!(due.rows.iter().any(|r| r.id == joseph.invoice_id) && !due.rows.iter().any(|r| r.id == abdul.invoice_id));

    // Void: needs a reason, never a paid bill, only once.
    let mut tx = db.begin().await.unwrap();
    assert!(bills::void(&mut tx, &joseph.invoice_id, "  ").await.is_err());
    assert!(bills::void(&mut tx, &abdul.invoice_id, "Wrong patient").await.is_err());
    bills::void(&mut tx, &joseph.invoice_id, "Billed twice").await.unwrap();
    assert!(bills::void(&mut tx, &joseph.invoice_id, "Again").await.is_err());
    tx.commit().await.unwrap();
    let j = bills::bill(&db, &joseph.invoice_id).await.unwrap();
    assert_eq!((j.row.status.as_str(), j.row.balance, j.void_reason.as_deref(), j.can_void), ("void", 0, Some("Billed twice"), false));

    // Refund ₹200 of Abdul's ₹550, then the rest: Refunded. Not a rupee more.
    let back = |amount: i64| RefundIn { amount, method: Method::Cash, reason: "ECG not done".into(), reference: None };
    let mut tx = db.begin().await.unwrap();
    let r1 = bills::refund(&mut tx, &abdul.invoice_id, &back(20_000), &user).await.unwrap();
    assert_eq!(r1.status, "paid");
    assert!(r1.refund_no.contains("/RF/"));
    assert!(bills::refund(&mut tx, &abdul.invoice_id, &back(40_000), &user).await.is_err());
    assert!(bills::refund(&mut tx, &abdul.invoice_id, &RefundIn { reason: " ".into(), ..back(100) }, &user).await.is_err());
    let r2 = bills::refund(&mut tx, &abdul.invoice_id, &back(35_000), &user).await.unwrap();
    assert_eq!(r2.status, "refunded");
    tx.commit().await.unwrap();
    let a = bills::bill(&db, &abdul.invoice_id).await.unwrap();
    assert_eq!((a.row.amount_refunded, a.refundable, a.refunds.len()), (55_000, 0, 2));
    assert_eq!(a.payments[0].refunded, 55_000);

    // The insurance account owes Lakshmi's bill; it pays by bank transfer (needs a reference).
    let owed = bills::outstanding(&db, "accounts").await.unwrap();
    let row = owed.rows.iter().find(|r| r.id == account).unwrap();
    assert_eq!((row.owed, row.ageing[0]), (lakshmi.total, lakshmi.total));
    assert_eq!(owed.accounts_total, lakshmi.total);
    let patients = bills::outstanding(&db, "patients").await.unwrap();
    // Reminders: once a day, not for someone who owes nothing, and one that could not go out does not count.
    let joseph_id = &card("Joseph Varghese").patient_id;
    assert!(bills::remind_dues(&db, joseph_id).await.is_err(), "the only bill was voided");
    let who = patients.rows.iter().find(|r| r.has_phone).expect("a patient with a phone owes money").clone();
    assert_eq!((who.reminded_at, who.reminded_today), (None, false));
    let row = async || bills::outstanding(&db, "patients").await.unwrap().rows.into_iter().find(|r| r.id == who.id).unwrap();
    let log =
        async || patient_messages::log(&db, Some(&who.id), 50).await.unwrap().into_iter().filter(|m| m.event == "billing.dues_reminder").collect::<Vec<_>>();
    let mut tx = db.begin().await.unwrap();
    patient_messages::set_switch(&mut tx, "billing.dues_reminder", false).await.unwrap();
    tx.commit().await.unwrap();
    assert!(bills::remind_dues(&db, &who.id).await.is_err(), "switched off");
    let mut tx = db.begin().await.unwrap();
    patient_messages::set_switch(&mut tx, "billing.dues_reminder", true).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(bills::remind_dues(&db, &who.id).await.unwrap(), who.owed);
    assert!(bills::remind_dues(&db, &who.id).await.is_err(), "once a day");
    let sent = log().await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].detail.starts_with(&clinicflow_domain::Paise(who.owed).to_string()));
    assert!(row().await.reminded_today);
    patient_messages::mark(&db, &sent[0].id, "skipped", Some("WhatsApp is not connected")).await.unwrap();
    let r = row().await;
    assert!(!r.reminded_today);
    assert_eq!(r.not_sent.as_deref(), Some("WhatsApp is not connected"));
    bills::remind_dues(&db, &who.id).await.unwrap();
    assert_eq!(log().await.len(), 2);
    assert_eq!(row().await.not_sent, None);
    assert!(patients.patients_total > 0, "the demo's earlier dues");
    assert!(!patients.rows.iter().any(|r| r.name == "Lakshmi Devi" && r.owed == lakshmi.total));
    let clinic: String = sqlx::query_scalar("SELECT id FROM clinics LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let bank = |reference: Option<&str>| billing::PaymentIn {
        method: Method::Bank,
        amount: Some(lakshmi.total),
        tendered: None,
        reference: reference.map(String::from),
    };
    assert!(bills::settle(&mut tx, &account, &clinic, &bank(None), &user).await.is_err());
    let receipt = bills::settle(&mut tx, &account, &clinic, &bank(Some("NEFT 99812")), &user).await.unwrap();
    tx.commit().await.unwrap();
    assert!(receipt.contains("/RC/"));
    assert_eq!(bills::account(&db, &account).await.unwrap().owed, 0);
    let paid_by: Option<String> =
        sqlx::query_scalar(&db.sql("SELECT credit_account_id FROM payments WHERE receipt_no = ?")).bind(&receipt).fetch_one(db.pool()).await.unwrap();
    assert_eq!(paid_by.as_deref(), Some(account.as_str()));

    // Today's money: ₹550 cash in, ₹550 cash back, the insurer's transfer.
    let c = bills::collections(&db, &today()).await.unwrap();
    assert_eq!(c.received, 55_000 + lakshmi.total);
    assert_eq!((c.refunded, c.net, c.cash_in_hand), (55_000, lakshmi.total, 0));
    assert!(c.by_method.iter().any(|l| l.key == "bank" && l.amount == lakshmi.total));
    assert!(c.billed >= 55_000 + lakshmi.total, "void bills are not counted");
    assert_eq!(c.refunds.len(), 2);

    // After the refunds, Abdul's payments less what was given back are the money lines.
    let s = on_paper("Abdul Salam").await;
    assert!(s.given_back > 0 && s.money.iter().any(|m| m.amount < 0));
    assert_eq!(s.money.iter().map(|m| m.amount).sum::<i64>(), s.paid - s.given_back);
    assert_eq!(s.billed, s.paid + s.due);
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}
