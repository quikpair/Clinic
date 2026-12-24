//! Port step 7g: told once when a sale takes a medicine down to its reorder level, and one morning notice about expired,
//! expiring and low stock; expired units are listed first and never sold. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::billing::Method;
use clinicflow_domain::roles::Role;
use clinicflow_store::repo::stock::{self, NewMedicine, Receive, ReceiveLine, SupplierIn};
use clinicflow_store::repo::{auth, billing, notifications, pharmacy, setup, stock_alerts};
use clinicflow_store::{Db, day_ms, day_of, today};

const DAY: i64 = 24 * 3_600_000;
const HOUR: i64 = 3_600_000;

#[tokio::test]
async fn low_and_expiring() {
    let dir = std::env::temp_dir().join(format!("cf-alert-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    let company = setup::Company {
        name: "Care Clinics".into(),
        code: "CCL".into(),
        clinic_name: "Main".into(),
        clinic_code: "MAIN".into(),
        owner_name: "Owner".into(),
        owner_email: "owner@care.test".into(),
        owner_password: "owner-pass-1".into(),
    };
    let owner = setup::company(&db, &company).await.unwrap();
    let main: String = sqlx::query_scalar("SELECT id FROM clinics").fetch_one(db.pool()).await.unwrap();
    let start = day_ms(&today());
    let in_days = |n: i64| day_of(start + n * DAY);

    let mut tx = db.begin().await.unwrap();
    let ph = auth::create_user(&mut tx, "ph@care.test", "Shibu", Role::Pharmacist, "pass-word-1", Some(&main)).await.unwrap();
    let nurse = auth::create_user(&mut tx, "nurse@care.test", "Nisha", Role::Nurse, "pass-word-1", Some(&main)).await.unwrap();
    let new = |name: &str, level: i64| {
        serde_json::from_value::<NewMedicine>(serde_json::json!({"name": name, "pack_size": 1, "reorder_level": level, "mrp_per_pack": 300})).unwrap()
    };
    let pcm = stock::add_medicine(&mut tx, &new("Paracetamol", 20)).await.unwrap();
    let ors = stock::add_medicine(&mut tx, &new("ORS", 0)).await.unwrap();
    let kpd = stock::add_supplier(&mut tx, &SupplierIn { name: "Kerala Pharma".into(), gstin: None, phone: None, address: None }).await.unwrap();
    let line = |medicine: &str, batch: &str, expiry: String, packs| ReceiveLine {
        medicine_id: medicine.into(),
        batch_no: batch.into(),
        expiry,
        packs,
        free_packs: 0,
        cost_per_pack: 200,
        mrp_per_pack: 300,
    };
    let lines =
        vec![line(&pcm, "P1", in_days(30), 25), line(&pcm, "P2", in_days(300), 10), line(&ors, "O1", in_days(60), 5), line(&ors, "O2", in_days(200), 4)];
    let bill = Receive { supplier_id: kpd, bill_no: "B1".into(), bill_date: today(), lines, purchase_order_id: None };
    stock::receive(&mut tx, &main, &bill, &owner).await.unwrap();
    tx.commit().await.unwrap();

    let sell = async |medicine: &str, quantity: i64| {
        let sale = pharmacy::Sale {
            patient_id: None,
            prescription_id: None,
            lines: vec![pharmacy::SaleLine { medicine_id: medicine.into(), quantity }],
            discount_pct: 0,
            payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
        };
        let mut tx = db.begin().await.unwrap();
        pharmacy::sell(&mut tx, &sale, &owner, &main, false, 20).await.unwrap();
        tx.commit().await.unwrap();
    };
    let told = async |user: &str, kind: &str| {
        let all = notifications::for_user(&db, user, 50).await.unwrap();
        all.into_iter().rev().filter(|n| n.kind == kind).map(|n| format!("{}: {}", n.title, n.body.unwrap_or_default())).collect::<Vec<_>>()
    };

    // 35 → 25: fine. → 19 across two batches: told once. → 18: not again. → 0: nothing new either.
    for (qty, times) in [(10, 0), (6, 1), (1, 1), (18, 1)] {
        sell(&pcm, qty).await;
        assert_eq!(told(&ph, "pharmacy.low_stock").await.len(), times, "after {qty}");
    }
    assert_eq!(told(&ph, "pharmacy.low_stock").await, ["Paracetamol is running low: 19 left on the shelf, reorder at 20"]);
    sell(&ors, 2).await;
    assert_eq!(told(&ph, "pharmacy.low_stock").await.len(), 1, "no reorder level, no alert");

    // O2 passed its date on the shelf: listed first, not for sale.
    sqlx::query(&db.sql("UPDATE stock_batches SET expiry_date = ? WHERE batch_no = 'O2'")).bind(in_days(-1)).execute(db.pool()).await.unwrap();
    let s = stock::shelf(&db, &main, "", "expiring").await.unwrap();
    assert_eq!((s.expiring, s.rows[0].name.as_str(), s.rows[0].expired, s.rows[0].on_shelf), (1, "ORS", 4, 3));
    assert_eq!(pharmacy::search(&db, &main, "ors", 5).await.unwrap()[0].in_stock, 3);

    // One morning notice, only in the morning, only to those who keep the stock.
    assert_eq!(stock_alerts::morning(&db, start + 7 * HOUR).await.unwrap(), 0, "too early");
    assert_eq!(stock_alerts::morning(&db, start + 10 * HOUR).await.unwrap(), 0, "too late");
    assert_eq!(stock_alerts::morning(&db, start + 8 * HOUR).await.unwrap(), 1);
    assert_eq!(stock_alerts::morning(&db, start + 9 * HOUR).await.unwrap(), 0, "once a day");
    let want = "Pharmacy stock today: 1 batch expired: take it off the shelf · 1 batch expires in 60 days · 1 medicine running low";
    assert_eq!(told(&ph, "pharmacy.stock_today").await, [want]);
    assert!(notifications::for_user(&db, &nurse, 50).await.unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
