//! Port step 7a: pharmacy stock — a clinic's first shelf, a new medicine, goods received from a supplier's bill (packs,
//! free packs, a topped-up batch, a duplicate bill refused), corrections with reasons (never below zero), returns to the
//! supplier, paying the supplier and what is owed. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_store::Db;
use clinicflow_store::repo::setup;
use clinicflow_store::repo::stock::{self, Adjust, NewMedicine, PayIn, Receive, ReceiveLine, ReturnIn, ReturnLine, SupplierIn};

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-stock-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    let c = setup::Company {
        name: "Care Clinics".into(),
        code: "CCL".into(),
        clinic_name: "Main".into(),
        clinic_code: "MAIN".into(),
        owner_name: "Owner".into(),
        owner_email: "owner@care.test".into(),
        owner_password: "owner-pass-1".into(),
    };
    let owner = setup::company(&db, &c).await.unwrap();
    let main: String = sqlx::query_scalar("SELECT id FROM clinics").fetch_one(db.pool()).await.unwrap();
    (db, owner, main, dir)
}

fn line(med: &str, batch: &str, expiry: &str, packs: i64, free: i64, cost: i64, mrp: i64) -> ReceiveLine {
    ReceiveLine { medicine_id: med.into(), batch_no: batch.into(), expiry: expiry.into(), packs, free_packs: free, cost_per_pack: cost, mrp_per_pack: mrp }
}

#[tokio::test]
async fn receive_correct_return_and_pay() {
    let (db, owner, main, dir) = company().await;
    let next_year = format!("{}-11", clinicflow_store::today()[..4].parse::<i32>().unwrap() + 1);

    let mut tx = db.begin().await.unwrap();
    let pcm = stock::add_medicine(
        &mut tx,
        &serde_json::from_value::<NewMedicine>(serde_json::json!({"name": "Paracetamol 650 mg", "pack_size": 15, "reorder_level": 100, "mrp_per_pack": 3_150}))
            .unwrap(),
    )
    .await
    .unwrap();
    let kpd = stock::add_supplier(&mut tx, &SupplierIn { name: "Kerala Pharma".into(), gstin: Some("32abcde1234f1z5".into()), phone: None, address: None })
        .await
        .unwrap();
    assert!(stock::add_supplier(&mut tx, &SupplierIn { name: "Bad".into(), gstin: Some("123".into()), phone: None, address: None }).await.is_err());
    tx.commit().await.unwrap();

    // Barcodes: found by the whole code only, one medicine each, and taken off when left out.
    let codes = |c: &[&str]| c.iter().map(|c| c.to_string()).collect::<Vec<_>>();
    let mut tx = db.begin().await.unwrap();
    stock::set_barcodes(&mut tx, &pcm, &codes(&[" 8901234567890 ", "8901234567890", "", "ALT-1"])).await.unwrap();
    let other = serde_json::json!({"name": "Cetirizine 10 mg", "pack_size": 10, "barcodes": ["8909999"]});
    let cet = stock::add_medicine(&mut tx, &serde_json::from_value::<NewMedicine>(other).unwrap()).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let taken = stock::set_barcodes(&mut tx, &cet, &codes(&["ALT-1"])).await.unwrap_err().to_string();
    assert!(taken.contains("already on Paracetamol 650 mg"), "{taken}");
    assert!(stock::set_barcodes(&mut tx, "nobody", &codes(&["1"])).await.is_err());
    tx.rollback().await.unwrap();
    let find =
        |q: &'static str| async { clinicflow_store::repo::pharmacy::search(&db, &main, q, 5).await.unwrap().into_iter().map(|m| m.id).collect::<Vec<_>>() };
    assert_eq!((find("8901234567890").await, find("890123").await.len()), (vec![pcm.clone()], 0));
    assert_eq!(stock::shelf(&db, &main, "ALT-1", "all").await.unwrap().rows.len(), 1);
    let mut tx = db.begin().await.unwrap();
    stock::set_barcodes(&mut tx, &pcm, &codes(&["8901234567890"])).await.unwrap();
    stock::set_barcodes(&mut tx, &cet, &codes(&["ALT-1"])).await.unwrap();
    // Out of the list again, so the counts below are for one medicine.
    sqlx::query(&tx.sql("UPDATE medicines SET is_active = 0 WHERE id = ?")).bind(&cet).execute(&mut *tx.tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(stock::medicine(&db, &main, &pcm).await.unwrap().barcodes, ["8901234567890"]);

    // A brand-new clinic gets its shelf; nothing on it yet and the medicine is low.
    let s = stock::shelf(&db, &main, "", "all").await.unwrap();
    assert_eq!((s.medicines, s.low), (1, 1));
    assert_eq!(s.rows[0].on_shelf, 0);

    // 20 packs + 2 free of 15 tablets at ₹18.50 a pack (12 % GST).
    let bill = Receive {
        supplier_id: kpd.clone(),
        bill_no: "KPD/2456".into(),
        bill_date: clinicflow_store::today(),
        lines: vec![line(&pcm, "pcm2512", &next_year, 20, 2, 1_850, 3_150)],
        purchase_order_id: None,
    };
    let mut tx = db.begin().await.unwrap();
    let r = stock::receive(&mut tx, &main, &bill, &owner).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!((r.subtotal, r.tax_total, r.total), (37_000, 4_440, 41_440));
    assert!(r.receipt_no.starts_with("MAIN/GRN/"));
    let m = stock::medicine(&db, &main, &pcm).await.unwrap();
    assert_eq!(m.medicine.on_shelf, 330);
    assert_eq!((m.batches[0].batch_no.as_str(), m.batches[0].mrp, m.batches[0].purchase_price), ("PCM2512", 210, 123));
    assert!(m.batches[0].expiry_date.ends_with("-11-30"));

    // The same bill twice is refused; an expired batch is refused.
    let mut tx = db.begin().await.unwrap();
    assert!(stock::receive(&mut tx, &main, &bill, &owner).await.is_err());
    tx.rollback().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let old = Receive { bill_no: "OLD".into(), lines: vec![line(&pcm, "X1", "2020-01", 1, 0, 100, 200)], ..bill.clone() };
    assert!(stock::receive(&mut tx, &main, &old, &owner).await.is_err());
    tx.rollback().await.unwrap();

    // Another bill with the same batch tops it up.
    let mut tx = db.begin().await.unwrap();
    let again = Receive { bill_no: "KPD/2470".into(), lines: vec![line(&pcm, "PCM2512", &next_year, 2, 0, 1_850, 3_150)], ..bill.clone() };
    stock::receive(&mut tx, &main, &again, &owner).await.unwrap();
    tx.commit().await.unwrap();
    let m = stock::medicine(&db, &main, &pcm).await.unwrap();
    assert_eq!((m.batches.len(), m.medicine.on_shelf), (1, 360));
    let batch = m.batches[0].id.clone();

    // Corrections: damaged, counted fewer, written off; a reason is needed and stock never goes below zero.
    let adj = |action: &str, qty: i64, reason: &str| Adjust { batch_id: batch.clone(), action: action.into(), qty, reason: reason.into() };
    let mut tx = db.begin().await.unwrap();
    assert!(stock::adjust(&mut tx, &main, &adj("damage", 5, " "), &owner).await.is_err());
    stock::adjust(&mut tx, &main, &adj("damage", 15, "Strip torn"), &owner).await.unwrap();
    stock::adjust(&mut tx, &main, &adj("count", -5, "Stock count"), &owner).await.unwrap();
    stock::adjust(&mut tx, &main, &adj("write_off", 5, "Thrown away"), &owner).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    assert!(stock::adjust(&mut tx, &main, &adj("write_off", 50, "Too many"), &owner).await.is_err());
    tx.rollback().await.unwrap();
    let m = stock::medicine(&db, &main, &pcm).await.unwrap();
    assert_eq!((m.batches[0].available, m.batches[0].damaged), (340, 10));
    // Every movement adds up to what is held.
    let held: i64 = sqlx::query_scalar("SELECT CAST(SUM(quantity) AS BIGINT) FROM stock_movements").fetch_one(db.pool()).await.unwrap();
    assert_eq!(held, 350);
    assert!(m.movements.iter().any(|mv| mv.reason.as_deref() == Some("Strip torn")));

    // Return the 10 damaged at cost (₹1.23 + 12 %) and pay ₹400: owed goes down.
    let mut tx = db.begin().await.unwrap();
    let credit = stock::return_goods(
        &mut tx,
        &main,
        &kpd,
        &ReturnIn {
            credit_note_no: Some("CN-9".into()),
            reason: Some("Damaged".into()),
            lines: vec![ReturnLine { batch_id: batch.clone(), from: "damaged".into(), qty: 10 }],
        },
        &owner,
    )
    .await
    .unwrap();
    assert_eq!(credit, 1_230 + 147);
    stock::pay(&mut tx, &kpd, &PayIn { amount: 40_000, method: "upi".into(), reference: Some("4471".into()), notes: None }, &owner).await.unwrap();
    assert!(stock::pay(&mut tx, &kpd, &PayIn { amount: 1, method: "gold".into(), reference: None, notes: None }, &owner).await.is_err());
    tx.commit().await.unwrap();
    let a = stock::account(&db, &kpd).await.unwrap();
    let billed = 41_440 + 3_700 + 444;
    assert_eq!(a.supplier.owed, billed - credit - 40_000);
    assert_eq!(a.ageing, [billed - credit - 40_000, 0, 0, 0]);
    assert_eq!(a.entries.len(), 4);
    assert_eq!(a.entries[0].balance, a.supplier.owed);
    assert_eq!(stock::receipts(&db, 10).await.unwrap().len(), 2);

    // The counter sells from the received batch.
    let found = clinicflow_store::repo::pharmacy::search(&db, &main, "paracetamol", 5).await.unwrap();
    assert_eq!((found[0].in_stock, found[0].mrp), (340, 210));

    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}
