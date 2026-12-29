//! Things a counter needs every day: a visit nobody billed stays on the list tomorrow, a visit with nothing to pay is
//! put aside with a reason, the printed bill, insurance accounts, a bill without a visit, changing a medicine or a
//! supplier, and a doctor who writes on paper. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::billing::Method;
use clinicflow_store::repo::{billing, bills, demo, lab, queue, stock};
use clinicflow_store::{Db, StoreError};

async fn fresh() -> (Db, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-daily-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();
    (db, dir)
}

async fn one(db: &Db, sql: &str) -> String {
    sqlx::query_scalar(sql).fetch_one(db.pool()).await.unwrap()
}

#[tokio::test]
async fn billing_counter() {
    let (db, dir) = fresh().await;
    let user = one(&db, "SELECT id FROM users WHERE email = 'reception@demo'").await;
    let ready = billing::ready_to_bill(&db, None).await.unwrap();
    let n = ready.len();
    assert!(n >= 3);

    // Yesterday's unbilled visits are still there, with their day; one that never came in is not.
    for sql in ["UPDATE invoices SET visit_date = '2020-01-05'", "UPDATE encounters SET visit_date = '2020-01-05'"] {
        sqlx::query(sql).execute(db.pool()).await.unwrap();
    }
    let planned: i64 = sqlx::query_scalar("SELECT CAST(COUNT(DISTINCT i.id) AS BIGINT) FROM invoices i JOIN encounters e ON e.id = i.encounter_id JOIN invoice_items x ON x.invoice_id = i.id WHERE e.status = 'planned' AND i.status = 'draft'").fetch_one(db.pool()).await.unwrap();
    let later = billing::ready_to_bill(&db, None).await.unwrap();
    assert_eq!(later.len() as i64, n as i64 - planned);
    assert!(later.iter().all(|c| c.visit_date == "2020-01-05"));

    // Someone at one clinic sees that clinic's visits only.
    let clinic = one(&db, "SELECT clinic_id FROM invoices WHERE status = 'draft' LIMIT 1").await;
    let here = billing::ready_to_bill(&db, Some(&clinic)).await.unwrap().len();
    assert!(here > 0 && here <= later.len());
    assert!(billing::ready_to_bill(&db, Some("elsewhere")).await.unwrap().is_empty());

    // Nothing to bill: a reason is needed, then it leaves the list and is not among the bills.
    let gone = later[0].clone();
    let mut tx = db.begin().await.unwrap();
    assert!(matches!(billing::put_aside(&mut tx, &gone.invoice_id, " ").await, Err(StoreError::Invalid(_))));
    billing::put_aside(&mut tx, &gone.invoice_id, "Free review").await.unwrap();
    tx.commit().await.unwrap();
    assert!(!billing::ready_to_bill(&db, None).await.unwrap().iter().any(|c| c.invoice_id == gone.invoice_id));

    // A bill without a visit, and how it prints.
    let service = one(&db, "SELECT id FROM services WHERE is_active = 1 AND default_price > 0 ORDER BY name LIMIT 1").await;
    let b = billing::CounterBill {
        patient_id: gone.patient_id.clone(),
        encounter_id: None,
        invoice_id: None,
        charges: vec![],
        extra: vec![serde_json::from_value(serde_json::json!({"service_id": service, "quantity": 2})).unwrap()],
        packages: vec![],
        discount_pct: 0,
        credit_account_id: None,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
        collect_dues: false,
    };
    let mut tx = db.begin().await.unwrap();
    let out = billing::counter_bill(&mut tx, &b, &user, Some(&clinic), false, 20).await.unwrap();
    tx.commit().await.unwrap();
    let p = bills::paper(&db, &out.invoice_id, None, true).await.unwrap();
    assert_eq!((p.bill.row.total, p.bill.row.balance, p.lines.len(), p.lines[0].quantity), (out.total, 0, 1, 2));
    assert_eq!(p.bill.payments.len(), 1);
    // The pharmacy cannot print a reception bill, and a draft is not a bill.
    assert!(bills::paper(&db, &out.invoice_id, Some("pharmacy"), true).await.is_err());
    assert!(bills::paper(&db, &later[1].invoice_id, None, false).await.is_err());

    // Insurance and company accounts.
    let mut a = billing::AccountInput { name: "Star Health".into(), kind: "insurance".into(), credit_days: 30, is_active: 1, ..Default::default() };
    let mut tx = db.begin().await.unwrap();
    let id = billing::save_account(&mut tx, None, &a).await.unwrap();
    assert!(matches!(billing::save_account(&mut tx, None, &a).await, Err(StoreError::Conflict(_))));
    (a.phone, a.is_active) = (Some("0484 1".into()), 0);
    billing::save_account(&mut tx, Some(&id), &a).await.unwrap();
    tx.commit().await.unwrap();
    let kept = billing::account_details(&db, &id).await.unwrap();
    assert_eq!((kept.phone.as_deref(), kept.kind.as_str(), kept.credit_days), (Some("0484 1"), "insurance", 30));
    assert!(!billing::credit_accounts(&db, false).await.unwrap().iter().any(|x| x.id == id));
    assert!(billing::credit_accounts(&db, true).await.unwrap().iter().any(|x| x.id == id));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn medicines_suppliers_queue_and_lab_rule() {
    let (db, dir) = fresh().await;
    let clinic = one(&db, "SELECT id FROM clinics ORDER BY name LIMIT 1").await;
    let new = |name: &str, gst: i64| -> stock::NewMedicine {
        serde_json::from_value(serde_json::json!({"name": name, "form": "tablet", "pack_size": 10, "unit": "tab", "schedule": "h", "tax_rate": gst, "mrp_per_pack": 5000, "hsn_code": "3004"})).unwrap()
    };
    let mut tx = db.begin().await.unwrap();
    let id = stock::add_medicine(&mut tx, &new("Testmol 5 mg", 12)).await.unwrap();
    stock::save_medicine(&mut tx, Some(&id), &new("Testmol 5mg", 5)).await.unwrap();
    assert!(matches!(stock::save_medicine(&mut tx, None, &new("testmol 5MG", 5)).await, Err(StoreError::Conflict(_))));
    let sid = stock::add_supplier(&mut tx, &serde_json::from_value(serde_json::json!({"name": "Old name"})).unwrap()).await.unwrap();
    stock::save_supplier(&mut tx, Some(&sid), &serde_json::from_value(serde_json::json!({"name": "New name", "phone": "99"})).unwrap()).await.unwrap();
    tx.commit().await.unwrap();
    let m = stock::medicine(&db, &clinic, &id).await.unwrap().medicine;
    assert_eq!((m.name.as_str(), m.tax_rate, m.default_mrp, m.hsn_code.as_deref()), ("Testmol 5mg", 5, Some(500), Some("3004")));
    let s = stock::suppliers(&db).await.unwrap().into_iter().find(|s| s.id == sid).unwrap();
    assert_eq!((s.name.as_str(), s.phone.as_deref()), ("New name", Some("99")));

    // One with stock stays; one without leaves the list.
    let stocked = one(&db, "SELECT medicine_id FROM stock WHERE qty_available > 0 LIMIT 1").await;
    let mut tx = db.begin().await.unwrap();
    assert!(matches!(stock::stop_medicine(&mut tx, &stocked).await, Err(StoreError::Conflict(_))));
    stock::stop_medicine(&mut tx, &id).await.unwrap();
    tx.commit().await.unwrap();
    assert!(stock::medicine(&db, &clinic, &id).await.is_err());

    // A doctor on paper: called, gone in, done. The visit is finished.
    let token = one(
        &db,
        "SELECT t.id FROM queue_tokens t JOIN encounters e ON e.id = t.encounter_id WHERE t.status = 'waiting' AND e.status = 'arrived' ORDER BY t.id LIMIT 1",
    )
    .await;
    assert!(matches!(queue::done(&db, &token, None).await, Err(StoreError::Conflict(_))));
    queue::start(&db, &token, None).await.unwrap();
    let t = queue::done(&db, &token, None).await.unwrap();
    assert_eq!((t.status.as_str(), t.encounter_status.as_deref()), ("completed", Some("finished")));

    assert!(lab::second_verifier(&db).await.unwrap());
    lab::set_second_verifier(&db, false).await.unwrap();
    assert!(!lab::second_verifier(&db).await.unwrap());
    let _ = std::fs::remove_dir_all(dir);
}
