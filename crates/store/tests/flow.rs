//! End to end on a real SQLite database: demo clinic → reception billing → pharmacy sale.

use clinicflow_domain::billing::Method;
use clinicflow_store::repo::{auth, billing, demo, encounters, patients, pharmacy, reservations, whatsapp};
use clinicflow_store::{Db, Sealer, Tenants, outbox};

async fn fresh() -> (Db, tempdir::Dir) {
    let dir = tempdir::Dir::new();
    let url = clinicflow_store::testing::database_url(dir.0.as_path(), "t").await.unwrap();
    let db = Db::connect(&url, "test-device").await.unwrap();
    db.migrate_tenant().await.unwrap();
    db.migrate_tenant().await.unwrap(); // running twice is harmless
    assert!(demo::seed(&db).await.unwrap());
    assert!(!demo::seed(&db).await.unwrap(), "seeds only once");
    (db, dir)
}

mod tempdir {
    pub struct Dir(pub std::path::PathBuf);
    impl Dir {
        pub fn new() -> Dir {
            let p = std::env::temp_dir().join(format!("cf-test-{}", clinicflow_domain::new_id()));
            std::fs::create_dir_all(&p).unwrap();
            Dir(p)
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
    assert_eq!(user.role, "receptionist");
    assert_eq!(user.roles, vec!["receptionist".to_owned()]);
    assert!(!user.is_admin());
    assert!(user.clinic_id.is_some());
    assert_eq!(auth::user_by_token(&db, &token).await.unwrap().id, user.id);
    auth::logout(&db, &token).await.unwrap();
    assert!(auth::user_by_token(&db, &token).await.is_err());
}

#[tokio::test]
async fn reception_bills_with_earlier_due() {
    let (db, _d) = fresh().await;
    let ready = billing::ready_to_bill(&db, None).await.unwrap();
    assert_eq!(ready.len(), 4, "all four of today's patients have something to pay");
    let abdul = ready.iter().find(|r| r.patient_name == "Abdul Salam").unwrap();
    assert_eq!(abdul.earlier_due, 115_000);
    assert_eq!(abdul.items.len(), 2);
    let lakshmi = ready.iter().find(|r| r.patient_name == "Lakshmi Devi").unwrap();
    assert_eq!(lakshmi.status, "planned");
    assert_eq!(abdul.token.as_deref(), Some("AM-02"), "token prefix from the doctor's initials");
    let enc = encounters::get(&db, &abdul.encounter_id).await.unwrap();
    assert!(enc.encounter_no.starts_with("PMN/V/"), "{}", enc.encounter_no);
    assert_eq!(enc.age, Some(58));
    assert_eq!(patients::get(&db, &abdul.patient_id).await.unwrap().mrn, "ASC-000002");

    // Abdul: consultation 300 + ECG 250 = 550, plus earlier 1,150 → collect 1,700 in cash from 2,000.
    let mut tx = db.begin().await.unwrap();
    let out = billing::counter_bill(
        &mut tx,
        &billing::CounterBill {
            patient_id: abdul.patient_id.clone(),
            encounter_id: Some(abdul.encounter_id.clone()),
            invoice_id: Some(abdul.invoice_id.clone()),
            charges: abdul.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), quantity: c.quantity }).collect(),
            extra: vec![],
            packages: vec![],
            discount_pct: 0,
            credit_account_id: None,
            payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: Some(200_000), reference: None }),
            collect_dues: true,
        },
        "user",
        None,
        false,
        20,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(out.total, 55_000);
    assert_eq!(out.amount_paid, 170_000);
    assert_eq!(out.balance, 0);
    assert_eq!(out.change, Some(30_000));
    assert!(out.invoice_no.starts_with("PMN/INV/"), "{}", out.invoice_no);
    assert_eq!(billing::patient_due(&db, &abdul.patient_id).await.unwrap(), 0);
    assert_eq!(billing::ready_to_bill(&db, None).await.unwrap().len(), 3);

    // The WhatsApp receipt is waiting in the outbox.
    let jobs = outbox::claim(&db, 10).await.unwrap();
    assert!(jobs.iter().any(|j| j.kind == "whatsapp.template" && j.payload().to_string().contains("payment.received")));

    // A discount over 20 % needs an administrator.
    let mut tx = db.begin().await.unwrap();
    let ready = billing::ready_to_bill(&db, None).await.unwrap();
    let joseph = ready.iter().find(|r| r.patient_name == "Joseph Varghese").unwrap();
    let bill = billing::CounterBill {
        patient_id: joseph.patient_id.clone(),
        encounter_id: Some(joseph.encounter_id.clone()),
        invoice_id: Some(joseph.invoice_id.clone()),
        charges: joseph.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), quantity: c.quantity }).collect(),
        extra: vec![],
        packages: vec![],
        discount_pct: 25,
        credit_account_id: None,
        payment: None,
        collect_dues: false,
    };
    assert!(billing::counter_bill(&mut tx, &bill, "user", None, false, 20).await.is_err());
    tx.rollback().await.unwrap();

    // Lakshmi pays before check-in: after paying by UPI she is checked in (waiting).
    let lak = ready.iter().find(|r| r.patient_name == "Lakshmi Devi").unwrap();
    let mut tx = db.begin().await.unwrap();
    let no_ref = billing::CounterBill {
        patient_id: lak.patient_id.clone(),
        encounter_id: Some(lak.encounter_id.clone()),
        invoice_id: Some(lak.invoice_id.clone()),
        charges: lak.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), quantity: c.quantity }).collect(),
        extra: vec![],
        packages: vec![],
        discount_pct: 0,
        credit_account_id: None,
        payment: Some(billing::PaymentIn { method: Method::Upi, amount: None, tendered: None, reference: None }),
        collect_dues: false,
    };
    assert!(billing::counter_bill(&mut tx, &no_ref, "user", None, false, 20).await.is_err(), "UPI needs a reference");
    tx.rollback().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let with_ref = billing::CounterBill {
        payment: Some(billing::PaymentIn { method: Method::Upi, amount: None, tendered: None, reference: Some("UTR123".into()) }),
        ..no_ref
    };
    billing::counter_bill(&mut tx, &with_ref, "user", None, false, 20).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(encounters::get(&db, &lak.encounter_id).await.unwrap().status, "arrived");
}

#[tokio::test]
async fn pharmacy_sells_from_prescription() {
    let (db, _d) = fresh().await;
    let clinic = encounters::clinic_ids(&db).await.unwrap().remove(0);
    let rx = pharmacy::waiting(&db, &clinic).await.unwrap();
    assert_eq!(rx.len(), 1);
    let card = &rx[0];
    assert_eq!(card.patient_name, "Sreejith P.");
    assert_eq!(card.items.len(), 3);
    assert_eq!(card.items[0].quantity, 30);
    assert_eq!(card.items[1].quantity, 60);
    assert_eq!(card.items[1].frequency, "1-0-1");
    assert!(card.prescription_no.as_deref().unwrap_or_default().starts_with("PMN/RX/"));
    assert!(card.items[2].medicine.is_none(), "Dolo 650 was written as typed");

    // The pharmacist gives Paracetamol 650 for the typed Dolo 650.
    let dolo = pharmacy::search(&db, &clinic, "paracetamol", 5).await.unwrap().remove(0);
    let mut lines: Vec<pharmacy::SaleLine> =
        card.items.iter().filter_map(|i| i.medicine.as_ref().map(|m| pharmacy::SaleLine { medicine_id: m.id.clone(), quantity: i.quantity })).collect();
    lines.push(pharmacy::SaleLine { medicine_id: dolo.id.clone(), quantity: 10 });
    let sale = pharmacy::Sale {
        patient_id: Some(card.patient_id.clone()),
        prescription_id: Some(card.id.clone()),
        lines,
        discount_pct: 0,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: Some(50_000), reference: None }),
    };
    let mut tx = db.begin().await.unwrap();
    let out = pharmacy::sell(&mut tx, &sale, "user", &clinic, false, 20).await.unwrap();
    tx.commit().await.unwrap();
    // 30 × 9.85 + 60 × 2.24 + 10 × 2.06 = 295.50 + 134.40 + 20.60 = 450.50 → ₹451.
    assert_eq!(out.total, 45_100);
    assert_eq!(out.change, Some(4_900));
    assert!(out.invoice_no.starts_with("PMN/INV/"));
    let moves: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stock_movements WHERE type = 'dispense'").fetch_one(db.pool()).await.unwrap();
    assert_eq!(moves, 3);
    let given: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM medication_dispenses").fetch_one(db.pool()).await.unwrap();
    assert_eq!(given, 3);
    assert!(pharmacy::waiting(&db, &clinic).await.unwrap().is_empty());
    let telmi = pharmacy::search(&db, &clinic, "telmisartan", 5).await.unwrap().remove(0);
    assert_eq!(telmi.in_stock, 16);

    // Selling the same prescription twice is refused; Schedule H without a prescription too.
    let mut tx = db.begin().await.unwrap();
    assert!(pharmacy::sell(&mut tx, &sale, "user", &clinic, false, 20).await.is_err());
    tx.rollback().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let no_rx = pharmacy::Sale {
        patient_id: None,
        prescription_id: None,
        lines: vec![pharmacy::SaleLine { medicine_id: telmi.id.clone(), quantity: 10 }],
        discount_pct: 0,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
    };
    assert!(pharmacy::sell(&mut tx, &no_rx, "user", &clinic, false, 20).await.is_err());
    tx.rollback().await.unwrap();
    // More than in stock is refused.
    let mut tx = db.begin().await.unwrap();
    let too_many = pharmacy::Sale {
        patient_id: None,
        prescription_id: None,
        lines: vec![pharmacy::SaleLine { medicine_id: dolo.id.clone(), quantity: 10_000 }],
        discount_pct: 0,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
    };
    assert!(pharmacy::sell(&mut tx, &too_many, "user", &clinic, false, 20).await.is_err());
}

#[tokio::test]
async fn medicines_kept_aside() {
    let (db, _d) = fresh().await;
    let clinic = encounters::clinic_ids(&db).await.unwrap().remove(0);
    let card = pharmacy::waiting(&db, &clinic).await.unwrap().remove(0);
    let (order, telmi) = (card.pharmacy_order_id.clone(), card.items[0].medicine.clone().unwrap());
    let buckets = || async {
        let q = db.sql("SELECT CAST(SUM(qty_available) AS BIGINT), CAST(SUM(qty_reserved) AS BIGINT) FROM stock WHERE medicine_id = ?");
        sqlx::query_as::<_, (i64, i64)>(&q).bind(&telmi.id).fetch_one(db.pool()).await.unwrap()
    };
    assert_eq!((telmi.in_stock, buckets().await), (46, (46, 0)));

    // Kept: gone from the shelf for everyone else, still there for this patient, at the same price.
    let mut tx = db.begin().await.unwrap();
    assert!(reservations::reserve(&mut tx, "another-clinic", &order, "u1").await.is_err());
    tx.rollback().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    assert_eq!(reservations::reserve(&mut tx, &clinic, &order, "u1").await.unwrap(), 90);
    tx.commit().await.unwrap();
    assert_eq!(buckets().await, (16, 30));
    assert_eq!(pharmacy::search(&db, &clinic, "telmisartan", 5).await.unwrap()[0].in_stock, 16);
    let kept = pharmacy::waiting(&db, &clinic).await.unwrap().remove(0);
    let mine = kept.items[0].medicine.clone().unwrap();
    assert!(kept.held_until.is_some());
    assert_eq!((mine.in_stock, mine.mrp, mine.next_batch), (46, telmi.mrp, telmi.next_batch.clone()));
    let mut tx = db.begin().await.unwrap();
    assert!(reservations::reserve(&mut tx, &clinic, &order, "u1").await.is_err(), "kept once");
    tx.rollback().await.unwrap();

    // Not before its time; then everything is back and the prescription waits again, once.
    let now = clinicflow_store::now_ms();
    assert_eq!(reservations::release_expired(&db, now).await.unwrap(), 0);
    assert_eq!(reservations::release_expired(&db, now + reservations::HOLD_MS + 1).await.unwrap(), 1);
    assert_eq!(reservations::release_expired(&db, now + reservations::HOLD_MS + 1).await.unwrap(), 0);
    assert_eq!(buckets().await, (46, 0));
    assert!(pharmacy::waiting(&db, &clinic).await.unwrap()[0].held_until.is_none());

    // Put back by hand.
    let mut tx = db.begin().await.unwrap();
    reservations::reserve(&mut tx, &clinic, &order, "u1").await.unwrap();
    reservations::release(&mut tx, &clinic, &order, "u1").await.unwrap();
    assert!(reservations::release(&mut tx, &clinic, &order, "u1").await.is_err());
    tx.commit().await.unwrap();
    assert_eq!(buckets().await, (46, 0));

    // Sold from what was kept, though it takes more than the shelf alone has; fewer than kept puts the rest back.
    let mut tx = db.begin().await.unwrap();
    reservations::reserve(&mut tx, &clinic, &order, "u1").await.unwrap();
    tx.commit().await.unwrap();
    let sale = pharmacy::Sale {
        patient_id: Some(card.patient_id.clone()),
        prescription_id: Some(card.id.clone()),
        lines: vec![pharmacy::SaleLine { medicine_id: telmi.id.clone(), quantity: 20 }],
        discount_pct: 0,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
    };
    let mut tx = db.begin().await.unwrap();
    pharmacy::sell(&mut tx, &sale, "u1", &clinic, false, 20).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(buckets().await, (26, 0));
    assert_eq!(reservations::release_expired(&db, now + 2 * reservations::HOLD_MS).await.unwrap(), 0, "used up");
    // The counts are what the movements say, so another device arrives at the same ones.
    for (bucket, count) in [("available", 26 - 46), ("reserved", 0)] {
        let q = db.sql("SELECT CAST(COALESCE(SUM(quantity), 0) AS BIGINT) FROM stock_movements WHERE medicine_id = ? AND bucket = ? AND type IN ('reserve', 'release', 'dispense')");
        assert_eq!(sqlx::query_scalar::<_, i64>(&q).bind(&telmi.id).bind(bucket).fetch_one(db.pool()).await.unwrap(), count, "{bucket}");
    }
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

    let control = Db::connect(&clinicflow_store::testing::database_url(d.0.as_path(), "control").await.unwrap(), "dev").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    let a = tenants
        .create("alshifa", "Al Shifa", &clinicflow_store::testing::database_url(d.0.as_path(), "a").await.unwrap(), "booking,billing,pharmacy,whatsapp", 2)
        .await
        .unwrap();
    let b = tenants.create("care", "Care", &clinicflow_store::testing::database_url(d.0.as_path(), "b").await.unwrap(), "booking", 1).await.unwrap();
    tenants.wa_register(&a.id, "pn1", "waba1").await.unwrap();
    assert_eq!(tenants.wa_tenant("pn1").await.unwrap().as_deref(), Some(a.id.as_str()));
    assert!(tenants.wa_taken_elsewhere(&b.id, "pn2", "waba1").await.unwrap(), "same business account");
    assert!(!tenants.wa_taken_elsewhere(&a.id, "pn1", "waba1").await.unwrap());
    assert!(tenants.by_slug("alshifa").await.unwrap().has_module("pharmacy"));
    let tdb = tenants.db(&a).await.unwrap();
    assert_eq!(whatsapp::active_number_count(&tdb).await.unwrap(), 0);
}

#[tokio::test]
async fn walk_in_gets_the_consultation_fee() {
    let (db, _d) = fresh().await;
    let docs = encounters::practitioners(&db, None).await.unwrap();
    let anu = docs.iter().find(|d| d.name == "Dr. Anu Mathew").unwrap();
    let mut lines_for = Vec::new();
    for (name, follow_up) in [("Walk In New", false), ("Walk In Review", true)] {
        let mut tx = db.begin().await.unwrap();
        let p = patients::create(&mut tx, &patients::NewPatient { name: name.into(), ..Default::default() }, None, None).await.unwrap();
        let c = encounters::CheckIn {
            patient_id: p.id.clone(),
            practitioner_id: anu.id.clone(),
            clinic_id: None,
            reason: String::new(),
            pay_first: true, // waits at billing, so it shows in "ready to bill"
            charges: vec![],
            follow_up,
        };
        encounters::check_in(&mut tx, &c, None).await.unwrap();
        tx.commit().await.unwrap();
        let card = billing::ready_to_bill(&db, None).await.unwrap().into_iter().find(|r| r.patient_id == p.id).expect("on the billing counter");
        lines_for.push(card.items);
    }
    let (new, review) = (&lines_for[0], &lines_for[1]);
    assert_eq!(new.len(), 1);
    assert_eq!((new[0].unit_price, new[0].description.as_str()), (30_000, "Consultation — Dr. Anu Mathew"), "the doctor's fee at this clinic");
    assert_eq!(new[0].practitioner_id.as_deref(), Some(anu.id.as_str()), "the line carries the doctor (fee shares)");
    assert!(new[0].service_id.is_some(), "linked to the CONSULT service");
    assert_eq!((review[0].unit_price, review[0].description.as_str()), (15_000, "Follow-up consultation — Dr. Anu Mathew"));
}
