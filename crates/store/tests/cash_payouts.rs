//! Port step 7c on the demo clinic: a cash drawer (float, cash taken, petty cash, cash given back, closing count),
//! and a doctor's revenue share earned when a bill is paid, part taken back by a refund, paid out, and a refund
//! after the payout coming off the next one. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::billing::Method;
use clinicflow_domain::share::Kind;
use clinicflow_store::repo::bills::{self, RefundIn};
use clinicflow_store::repo::cash::{self, CloseIn, ExpenseIn};
use clinicflow_store::repo::payouts::{self, PayIn, RuleIn};
use clinicflow_store::repo::{billing, demo};
use clinicflow_store::{Db, today};

#[tokio::test]
async fn drawer_shares_and_payouts() {
    let dir = std::env::temp_dir().join(format!("cf-cash-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();
    let q1 = |q: &'static str| {
        let db = db.clone();
        async move { sqlx::query_scalar::<_, String>(q).fetch_one(db.pool()).await.unwrap() }
    };
    let user = q1("SELECT id FROM users WHERE email = 'reception@demo'").await;
    let clinic = q1("SELECT id FROM clinics LIMIT 1").await;
    let anu = q1("SELECT id FROM practitioners WHERE name LIKE '%Anu%'").await;

    // Anu earns 70 % of her lines from today.
    let mut tx = db.begin().await.unwrap();
    let rule = |kind, value| RuleIn { practitioner_id: anu.clone(), service_id: None, clinic_id: None, kind, value, effective_from: None };
    assert!(payouts::add_rule(&mut tx, &rule(Kind::Percent, 0), &user).await.is_err());
    payouts::add_rule(&mut tx, &rule(Kind::Percent, 7_000), &user).await.unwrap();

    // Open the drawer with ₹1,000; nothing can be opened twice.
    assert!(cash::spend(&mut tx, &user, &ExpenseIn { category: "Tea".into(), amount: 100, note: None }).await.is_err(), "no drawer yet");
    cash::open(&mut tx, &user, &clinic, 100_000).await.unwrap();
    assert!(cash::open(&mut tx, &user, &clinic, 0).await.is_err());

    // Abdul pays his bill in cash: it goes into the drawer and Anu earns her share.
    let ready = billing::ready_to_bill(&db).await.unwrap();
    let abdul = ready.iter().find(|r| r.patient_name == "Abdul Salam").unwrap();
    // With the rule on, someone without an open drawer cannot take cash.
    cash::set_needs_drawer(&mut tx, true).await.unwrap();
    tx.commit().await.unwrap();
    assert!(cash::needs_drawer(&db).await.unwrap());
    let bill = billing::CounterBill {
        patient_id: abdul.patient_id.clone(),
        encounter_id: Some(abdul.encounter_id.clone()),
        invoice_id: Some(abdul.invoice_id.clone()),
        charges: abdul.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), quantity: c.quantity }).collect(),
        extra: vec![],
        packages: vec![],
        discount_pct: 0,
        credit_account_id: None,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
        collect_dues: false,
    };
    let other = q1("SELECT id FROM users WHERE email = 'accounts@demo'").await;
    let mut tx = db.begin().await.unwrap();
    let e = billing::counter_bill(&mut tx, &bill, &other, None, false, 20).await.unwrap_err().to_string();
    assert!(e.contains("Open your cash drawer"), "{e}");
    drop(tx);
    let mut tx = db.begin().await.unwrap();
    let out = billing::counter_bill(&mut tx, &bill, &user, None, false, 20).await.unwrap();
    tx.commit().await.unwrap();
    let anu_base: i64 =
        sqlx::query_scalar(&db.sql("SELECT CAST(SUM(total - tax_amount) AS BIGINT) FROM invoice_items WHERE invoice_id = ? AND practitioner_id = ?"))
            .bind(&out.invoice_id)
            .bind(&anu)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert!(anu_base > 0, "the consultation names Dr. Anu");
    let share = (anu_base * 7_000 + 5_000) / 10_000;
    let due = payouts::due(&db, &today()).await.unwrap();
    assert_eq!(due.iter().find(|d| d.practitioner_id == anu).unwrap().amount, share);

    // Petty cash ₹20, then ₹200 given back in cash: the drawer and the share both follow.
    let mut tx = db.begin().await.unwrap();
    assert!(cash::spend(&mut tx, &user, &ExpenseIn { category: " ".into(), amount: 100, note: None }).await.is_err());
    assert!(cash::spend(&mut tx, &user, &ExpenseIn { category: "Tea".into(), amount: 10_000_000, note: None }).await.is_err(), "more than the drawer has");
    cash::spend(&mut tx, &user, &ExpenseIn { category: "Tea and snacks".into(), amount: 2_000, note: Some("Morning".into()) }).await.unwrap();
    let back = |amount| RefundIn { amount, method: Method::Cash, reason: "ECG not done".into(), reference: None };
    bills::refund(&mut tx, &out.invoice_id, &back(20_000), &user).await.unwrap();
    tx.commit().await.unwrap();
    let d = cash::current(&db, &user).await.unwrap().unwrap();
    assert_eq!((d.sums.cash_in, d.sums.given_back, d.sums.petty), (out.amount_paid, 20_000, 2_000));
    assert_eq!(d.sums.expected, 100_000 + out.amount_paid - 20_000 - 2_000);
    assert_eq!(d.moves.len(), 2);
    let taken = clinicflow_domain::share::taken_back(share, 20_000, out.total);
    let lines = payouts::statement(&db, &anu, &today()).await.unwrap();
    assert_eq!(lines.iter().map(|l| l.amount).sum::<i64>(), share - taken);
    assert!(lines.iter().any(|l| l.kind == "taken_back" && l.refund_no.is_some()));

    // Close: a short count needs a reason.
    let expected = d.sums.expected;
    let mut tx = db.begin().await.unwrap();
    assert!(cash::close(&mut tx, &user, &CloseIn { counted: expected - 3_000, reason: None }).await.is_err());
    let closed = cash::close(&mut tx, &user, &CloseIn { counted: expected - 3_000, reason: Some("Change given twice".into()) }).await.unwrap();
    assert_eq!(closed.difference, -3_000);
    assert!(cash::close(&mut tx, &user, &CloseIn { counted: 0, reason: None }).await.is_err(), "already closed");
    tx.commit().await.unwrap();
    assert!(cash::current(&db, &user).await.unwrap().is_none());
    let shifts = cash::day(&db, &today()).await.unwrap();
    assert_eq!(shifts[0].counted, Some(expected - 3_000));

    // Pay Anu by bank transfer (needs a reference); then nothing is owed.
    let pay = |reference: Option<&str>| PayIn { practitioner_id: anu.clone(), upto: today(), method: Method::Bank, reference: reference.map(String::from) };
    let mut tx = db.begin().await.unwrap();
    assert!(payouts::pay(&mut tx, &clinic, &pay(None), &user).await.is_err());
    let paid = payouts::pay(&mut tx, &clinic, &pay(Some("NEFT 1")), &user).await.unwrap();
    tx.commit().await.unwrap();
    assert!(paid.payout_no.contains("/PO/"), "{}", paid.payout_no);
    assert_eq!(paid.amount, share - taken);
    assert!(payouts::due(&db, &today()).await.unwrap().iter().all(|d| d.practitioner_id != anu));
    let detail = payouts::payout(&db, &payouts::payouts(&db).await.unwrap()[0].id).await.unwrap();
    assert_eq!(detail.items.len() as i64, paid.lines);

    // Everything else given back after the payout: the rest of the share comes off the next payout.
    let mut tx = db.begin().await.unwrap();
    bills::refund(&mut tx, &out.invoice_id, &RefundIn { method: Method::Upi, reference: Some("UTR9".into()), ..back(out.total - 20_000) }, &user)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let owed = payouts::due(&db, &today()).await.unwrap();
    assert_eq!(owed.iter().find(|d| d.practitioner_id == anu).unwrap().amount, -(share - taken));
    let mut tx = db.begin().await.unwrap();
    assert!(payouts::pay(&mut tx, &clinic, &pay(Some("NEFT 2")), &user).await.is_err(), "nothing to pay while more was taken back");
    tx.rollback().await.unwrap();

    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}
