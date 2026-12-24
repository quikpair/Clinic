//! Pay first and the bank and cash accounts through the real routes: rules, refusals, going ahead with a reason, and
//! who may. SQLite, or Postgres with CF_TEST_POSTGRES.

mod common;

use clinicflow_store::repo::demo;
use common::Web;
use serde_json::{Value, json};

#[tokio::test]
async fn pay_first_and_accounts() {
    let w = Web::start("payfirst", "booking,reception,billing,pharmacy,laboratory,radiology,whatsapp").await;
    let owner = w.sign_in("owner@demo", demo::PASSWORD).await;
    let desk = w.sign_in("reception@demo", demo::PASSWORD).await;
    let accounts = w.sign_in("accounts@demo", demo::PASSWORD).await;
    let one = async |q: &'static str| sqlx::query_scalar::<_, String>(q).fetch_one(w.db.pool()).await.unwrap();
    let doctor = one("SELECT id FROM practitioners WHERE name LIKE '%Anu%'").await;
    let patient = one("SELECT id FROM patients WHERE full_name = 'Abdul Salam'").await;

    // Nobody but an administrator sets the rules; unknown words are refused.
    assert_eq!(w.call(&desk, "/admin/pay-first", None).await.0, 403);
    assert_ne!(w.call(&owner, "/admin/pay-first", Some(json!({"visit": "maybe"}))).await.0, 200);
    let rules = json!({"visit": "yes", "lab_sample": "yes", "scan_start": "yes", "medicines": "yes"});
    let check_in = json!({"patient_id": patient, "practitioner_id": doctor, "reason": "Review"});

    // Without the rule a visit joins the line at once; with it, once it is paid.
    let v = w.call(&desk, "/encounters", Some(check_in.clone())).await.1;
    assert!(v.to_string().contains("\"arrived\""), "{v}");
    w.data(&owner, "/admin/pay-first", Some(rules)).await;
    assert_eq!(w.data(&owner, "/admin/pay-first", None).await["rules"]["visit"], "yes");
    let id_of = |v: &Value| v["data"]["id"].as_str().or(v["id"].as_str()).unwrap_or_else(|| panic!("{v}")).to_owned();
    let status = async |id: &str| {
        let q = w.db.sql("SELECT status FROM encounters WHERE id = ?");
        sqlx::query_scalar::<_, String>(&q).bind(id).fetch_one(w.db.pool()).await.unwrap()
    };
    let first = id_of(&w.call(&desk, "/encounters", Some(check_in.clone())).await.1);
    assert_eq!(status(&first).await, "planned");
    let ready = w.data(&desk, "/billing/ready", None).await;
    let card = ready.as_array().unwrap().iter().find(|c| c["encounter_id"] == first.as_str()).unwrap_or_else(|| panic!("{ready}"));
    let lines: Vec<Value> = card["items"].as_array().unwrap().iter().map(|i| json!({"id": i["id"], "quantity": 1})).collect();
    let bill = json!({"patient_id": patient, "encounter_id": first, "invoice_id": card["invoice_id"], "charges": lines, "payment": {"method": "cash", "amount": 10_000}});
    let made = w.call(&desk, "/billing/invoices", Some(bill)).await.1;
    assert_eq!(status(&first).await, "planned", "a part is not enough: {made}");
    let invoice = made["data"]["invoice_id"].as_str().or(made["invoice_id"].as_str()).unwrap().to_owned();
    w.data(&accounts, &format!("/billing/bills/{invoice}/pay"), Some(json!({"method": "cash"}))).await;
    assert_eq!(status(&first).await, "arrived", "the rest was paid at Bills");

    // Let in without paying: only with the permission and a reason, and it is written down.
    let second = id_of(&w.call(&desk, "/encounters", Some(check_in)).await.1);
    let allow = |stage: &str, id: &str, reason: &str| json!({"stage": stage, "id": id, "reason": reason});
    assert_eq!(w.call(&desk, "/pay-first/allow", Some(allow("visit", &second, "Emergency"))).await.0, 403);
    assert_ne!(w.call(&accounts, "/pay-first/allow", Some(allow("visit", &second, " "))).await.0, 200);
    w.data(&accounts, "/pay-first/allow", Some(allow("visit", &second, "Emergency"))).await;
    assert_eq!(status(&second).await, "arrived");
    assert_ne!(w.call(&accounts, "/pay-first/allow", Some(allow("visit", &second, "Again"))).await.0, 200, "no longer waiting");

    // The lab: refused with the amount, then let go ahead.
    w.data(&owner, "/lab/catalog", None).await;
    let test = one("SELECT id FROM lab_tests WHERE is_orderable = 1 AND service_id IS NOT NULL ORDER BY code LIMIT 1").await;
    let order = w.data(&owner, "/lab/orders", Some(json!({"patient_id": patient, "tests": [test]}))).await;
    let order = order["order_id"].as_str().unwrap().to_owned();
    let collect = format!("/lab/orders/{order}/collect");
    let (code, v) = w.call(&owner, &collect, Some(json!({}))).await;
    assert!(code == 409 && v.to_string().contains(clinicflow_domain::pay_first::NOT_PAID), "{v}");
    w.data(&owner, "/pay-first/allow", Some(allow("lab_sample", &order, "Pays with the next visit"))).await;
    w.data(&owner, &collect, Some(json!({}))).await;

    // Medicines cannot go on the account while the rule is on; a clinic may differ from the company.
    let med = one("SELECT m.id FROM medicines m JOIN stock s ON s.medicine_id = m.id WHERE m.requires_prescription = 0 AND m.schedule NOT IN ('h', 'h1', 'x') AND s.qty_available > 5 ORDER BY m.name LIMIT 1").await;
    let sale = json!({"patient_id": patient, "lines": [{"medicine_id": med, "quantity": 1}]});
    let (code, v) = w.call(&owner, "/pharmacy/sales", Some(sale.clone())).await;
    assert!(code == 409 && v.to_string().contains(clinicflow_domain::pay_first::NOT_PAID), "{v}");
    for clinic in w.data(&owner, "/admin/pay-first", None).await["clinics"].as_array().unwrap() {
        w.data(&owner, &format!("/admin/pay-first?clinic_id={}", clinic["id"].as_str().unwrap()), Some(json!({"medicines": "no"}))).await;
    }
    w.data(&owner, "/pharmacy/sales", Some(sale)).await;

    // Accounts: the desk does not see them; the accountant moves money; only an administrator adds one.
    assert_eq!(w.call(&desk, "/accounts", None).await.0, 403);
    let new = json!({"name": "SBI", "kind": "bank", "is_active": true});
    assert_eq!(w.call(&accounts, "/accounts", Some(new.clone())).await.0, 403);
    let sbi = w.data(&owner, "/accounts", Some(new)).await["id"].as_str().unwrap().to_owned();
    let day = clinicflow_store::today();
    w.data(&accounts, "/accounts/moves", Some(json!({"from": "cash", "to": sbi, "amount": 5_000, "day": day}))).await;
    let s = w.data(&accounts, &format!("/accounts/{sbi}/statement?from={day}&to={day}"), None).await;
    assert_eq!((s["balance"].as_i64(), s["entries"][0]["what"].as_str()), (Some(5_000), Some("Moved from Cash in hand")), "{s}");
}
