//! End to end on a real SQLite database: demo clinic → reception billing → pharmacy sale.

use clinicflow_domain::billing::Method;
use clinicflow_store::repo::{auth, billing, demo, pharmacy, visits, whatsapp};
use clinicflow_store::{Db, Sealer, Tenants, outbox};

async fn fresh() -> (Db, tempdir::Dir) {
    let dir = tempdir::Dir::new();
    let db = Db::connect(&format!("sqlite://{}/t.db", dir.path()), "test-device").await.unwrap();
    db.migrate_tenant().await.unwrap();
    db.migrate_tenant().await.unwrap(); // running twice is harmless
    assert!(demo::seed(&db).await.unwrap());
    assert!(!demo::seed(&db).await.unwrap(), "seeds only once");
    (db, dir)
}

mod tempdir {
    pub struct Dir(std::path::PathBuf);
    impl Dir {
        pub fn new() -> Dir {
            let p = std::env::temp_dir().join(format!("cf-test-{}", clinicflow_domain::new_id()));
            std::fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
        pub fn path(&self) -> String {
            self.0.display().to_string()
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[tokio::test]
async fn sign_in() {
    let (db, _d) = fresh().await;
    assert!(auth::login(&db, "reception@demo", "wrong-password", "d1").await.is_err());
    assert!(auth::login(&db, "nobody@demo", demo::PASSWORD, "d1").await.is_err());
    let (token, user) = auth::login(&db, "Reception@Demo", demo::PASSWORD, "d1").await.unwrap();
    assert_eq!(user.role, "reception");
    assert_eq!(auth::user_by_token(&db, &token).await.unwrap().id, user.id);
    auth::logout(&db, &token).await.unwrap();
    assert!(auth::user_by_token(&db, &token).await.is_err());
}

#[tokio::test]
async fn reception_bills_with_earlier_due() {
    let (db, _d) = fresh().await;
    let ready = billing::ready_to_bill(&db).await.unwrap();
    assert_eq!(ready.len(), 4, "all four of today's patients have something to pay");
    let abdul = ready.iter().find(|r| r.patient_name == "Abdul Salam").unwrap();
    assert_eq!(abdul.earlier_due, 115_000);
    assert_eq!(abdul.items.len(), 2);
    let lakshmi = ready.iter().find(|r| r.patient_name == "Lakshmi Devi").unwrap();
    assert_eq!(lakshmi.status, "awaiting_payment");

    // Abdul: consultation 300 + ECG 250 = 550, plus earlier 1,150 → collect 1,700 in cash from 2,000.
    let mut tx = db.begin().await.unwrap();
    let out = billing::counter_bill(
        &mut tx,
        &billing::CounterBill {
            patient_id: abdul.patient_id.clone(),
            visit_id: Some(abdul.visit_id.clone()),
            charges: abdul.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), qty: c.qty }).collect(),
            extra: vec![],
            discount_pct: 0,
            credit_account_id: None,
            payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: Some(200_000), reference: None }),
            collect_dues: true,
        },
        "user",
        false,
        20,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(out.total, 55_000);
    assert_eq!(out.paid, 170_000);
    assert_eq!(out.balance, 0);
    assert_eq!(out.change, Some(30_000));
    assert!(out.bill_no.starts_with("INV/"));
    assert_eq!(billing::patient_due(&db, &abdul.patient_id).await.unwrap(), 0);
    assert_eq!(billing::ready_to_bill(&db).await.unwrap().len(), 3);

    // The WhatsApp receipt is waiting in the outbox.
    let jobs = outbox::claim(&db, 10).await.unwrap();
    assert!(jobs.iter().any(|j| j.kind == "whatsapp.template" && j.payload().to_string().contains("payment.received")));

    // A discount over 20 % needs an administrator.
    let mut tx = db.begin().await.unwrap();
    let ready = billing::ready_to_bill(&db).await.unwrap();
    let joseph = ready.iter().find(|r| r.patient_name == "Joseph Varghese").unwrap();
    let bill = billing::CounterBill {
        patient_id: joseph.patient_id.clone(),
        visit_id: Some(joseph.visit_id.clone()),
        charges: joseph.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), qty: c.qty }).collect(),
        extra: vec![],
        discount_pct: 25,
        credit_account_id: None,
        payment: None,
        collect_dues: false,
    };
    assert!(billing::counter_bill(&mut tx, &bill, "user", false, 20).await.is_err());
    drop(tx);

    // Lakshmi pays before check-in: after paying by UPI she is checked in (waiting).
    let lak = ready.iter().find(|r| r.patient_name == "Lakshmi Devi").unwrap();
    let mut tx = db.begin().await.unwrap();
    let no_ref = billing::CounterBill {
        patient_id: lak.patient_id.clone(),
        visit_id: Some(lak.visit_id.clone()),
        charges: lak.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), qty: c.qty }).collect(),
        extra: vec![],
        discount_pct: 0,
        credit_account_id: None,
        payment: Some(billing::PaymentIn { method: Method::Upi, amount: None, tendered: None, reference: None }),
        collect_dues: false,
    };
    assert!(billing::counter_bill(&mut tx, &no_ref, "user", false, 20).await.is_err(), "UPI needs a reference");
    drop(tx);
    let mut tx = db.begin().await.unwrap();
    let with_ref = billing::CounterBill {
        payment: Some(billing::PaymentIn { method: Method::Upi, amount: None, tendered: None, reference: Some("UTR123".into()) }),
        ..no_ref
    };
    billing::counter_bill(&mut tx, &with_ref, "user", false, 20).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(visits::get(&db, &lak.visit_id).await.unwrap().status, "waiting");
}

#[tokio::test]
async fn pharmacy_sells_from_prescription() {
    let (db, _d) = fresh().await;
    let rx = pharmacy::waiting(&db).await.unwrap();
    assert_eq!(rx.len(), 1);
    let card = &rx[0];
    assert_eq!(card.patient_name, "Sreejith P.");
    assert_eq!(card.items.len(), 3);
    assert_eq!(card.items[0].qty, 30);
    assert_eq!(card.items[1].qty, 60);
    assert!(card.items[2].medicine.is_none(), "Dolo 650 was written as typed");

    // The pharmacist gives Paracetamol 650 for the typed Dolo 650.
    let dolo = pharmacy::search(&db, "paracetamol", 5).await.unwrap().remove(0);
    let mut lines: Vec<pharmacy::SaleLine> =
        card.items.iter().filter_map(|i| i.medicine.as_ref().map(|m| pharmacy::SaleLine { medicine_id: m.id.clone(), qty: i.qty })).collect();
    lines.push(pharmacy::SaleLine { medicine_id: dolo.id.clone(), qty: 10 });
    let sale = pharmacy::Sale {
        patient_id: Some(card.patient_id.clone()),
        prescription_id: Some(card.id.clone()),
        lines,
        discount_pct: 0,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: Some(50_000), reference: None }),
    };
    let mut tx = db.begin().await.unwrap();
    let out = pharmacy::sell(&mut tx, &sale, "user", false, 20).await.unwrap();
    tx.commit().await.unwrap();
    // 30 × 9.85 + 60 × 2.24 + 10 × 2.06 = 295.50 + 134.40 + 20.60 = 450.50 → ₹451.
    assert_eq!(out.total, 45_100);
    assert_eq!(out.change, Some(4_900));
    assert!(out.bill_no.starts_with("PH/"));
    assert!(pharmacy::waiting(&db).await.unwrap().is_empty());
    let telmi = pharmacy::search(&db, "telmisartan", 5).await.unwrap().remove(0);
    assert_eq!(telmi.in_stock, 16);

    // Selling the same prescription twice is refused; Schedule H without a prescription too.
    let mut tx = db.begin().await.unwrap();
    assert!(pharmacy::sell(&mut tx, &sale, "user", false, 20).await.is_err());
    drop(tx);
    let mut tx = db.begin().await.unwrap();
    let no_rx = pharmacy::Sale {
        patient_id: None,
        prescription_id: None,
        lines: vec![pharmacy::SaleLine { medicine_id: telmi.id.clone(), qty: 10 }],
        discount_pct: 0,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
    };
    assert!(pharmacy::sell(&mut tx, &no_rx, "user", false, 20).await.is_err());
    drop(tx);
    // More than in stock is refused.
    let mut tx = db.begin().await.unwrap();
    let too_many = pharmacy::Sale {
        patient_id: None,
        prescription_id: None,
        lines: vec![pharmacy::SaleLine { medicine_id: dolo.id.clone(), qty: 10_000 }],
        discount_pct: 0,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
    };
    assert!(pharmacy::sell(&mut tx, &too_many, "user", false, 20).await.is_err());
}

#[tokio::test]
async fn whatsapp_messages_store_once_and_tenants_route() {
    let (db, d) = fresh().await;
    let conv = whatsapp::conversation(&db, "num1", "919800000001", "bot").await.unwrap();
    let again = whatsapp::conversation(&db, "num1", "919800000001", "closed").await.unwrap();
    assert_eq!(conv.id, again.id);
    let payload = serde_json::json!({});
    for _ in 0..2 {
        let mut tx = db.begin().await.unwrap();
        let _ = whatsapp::insert_message(
            &mut tx,
            &whatsapp::NewMessage {
                conversation_id: &conv.id,
                direction: "in",
                source: "patient",
                wamid: Some("wamid.1"),
                kind: "text",
                body: Some("Hi"),
                payload: &payload,
                status: "received",
                sent_by: None,
                at: 1,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(whatsapp::messages(&db, &conv.id, 10).await.unwrap().len(), 1);
    assert!(whatsapp::inbox_insert(&db, "msg:wamid.9", "message", &payload).await.unwrap());
    assert!(!whatsapp::inbox_insert(&db, "msg:wamid.9", "message", &payload).await.unwrap());

    let control = Db::connect(&format!("sqlite://{}/control.db", d.path()), "dev").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    let a = tenants.create("alshifa", "Al Shifa", &format!("sqlite://{}/a.db", d.path()), "booking,billing,pharmacy,whatsapp", 2).await.unwrap();
    let b = tenants.create("care", "Care", &format!("sqlite://{}/b.db", d.path()), "booking", 1).await.unwrap();
    tenants.wa_register(&a.id, "pn1", "waba1").await.unwrap();
    assert_eq!(tenants.wa_tenant("pn1").await.unwrap().as_deref(), Some(a.id.as_str()));
    assert!(tenants.wa_taken_elsewhere(&b.id, "pn2", "waba1").await.unwrap(), "same business account");
    assert!(!tenants.wa_taken_elsewhere(&a.id, "pn1", "waba1").await.unwrap());
    assert!(tenants.by_slug("alshifa").await.unwrap().has_module("pharmacy"));
    let tdb = tenants.db(&a).await.unwrap();
    assert_eq!(whatsapp::active_number_count(&tdb).await.unwrap(), 0);
}
