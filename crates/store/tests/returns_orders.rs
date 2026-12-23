//! Port step 7e: a counter sale partly returned (back on the shelf and damaged, money given back), returned in full,
//! purchase orders (approved at once, or waiting for someone else), goods received against an order, and reorder
//! suggestions. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::billing::Method;
use clinicflow_store::Db;
use clinicflow_store::repo::purchasing::{self, OrderIn, OrderLine};
use clinicflow_store::repo::sale_returns::{self, ReturnIn, ReturnLine};
use clinicflow_store::repo::stock::{self, NewMedicine, Receive, ReceiveLine, SupplierIn};
use clinicflow_store::repo::{billing, pharmacy, setup};

async fn company() -> (Db, String, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-ro-{}", clinicflow_domain::new_id()));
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

async fn on_shelf(db: &Db, med: &str) -> (i64, i64) {
    sqlx::query_as(&db.sql("SELECT CAST(SUM(qty_available) AS BIGINT), CAST(SUM(qty_damaged) AS BIGINT) FROM stock WHERE medicine_id = ?"))
        .bind(med)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn returns_orders_and_suggestions() {
    let (db, owner, main, dir) = company().await;
    let next_year = format!("{}-11", clinicflow_store::today()[..4].parse::<i32>().unwrap() + 1);
    let mut tx = db.begin().await.unwrap();
    let pcm = stock::add_medicine(
        &mut tx,
        &serde_json::from_value::<NewMedicine>(
            serde_json::json!({"name": "Paracetamol 650 mg", "pack_size": 10, "reorder_level": 100, "reorder_quantity": 200, "mrp_per_pack": 3_000}),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let kpd = stock::add_supplier(&mut tx, &SupplierIn { name: "Kerala Pharma".into(), gstin: None, phone: None, address: None }).await.unwrap();
    let line = |packs| ReceiveLine {
        medicine_id: pcm.clone(),
        batch_no: "P1".into(),
        expiry: next_year.clone(),
        packs,
        free_packs: 0,
        cost_per_pack: 2_000,
        mrp_per_pack: 3_000,
    };
    stock::receive(
        &mut tx,
        &main,
        &Receive { supplier_id: kpd.clone(), bill_no: "B1".into(), bill_date: clinicflow_store::today(), lines: vec![line(5)], purchase_order_id: None },
        &owner,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(on_shelf(&db, &pcm).await, (50, 0));

    // 50 on the shelf, level 100: suggest 200 tablets (20 packs) from Kerala Pharma at ₹20 a pack.
    let s = purchasing::suggestions(&db).await.unwrap();
    assert_eq!((s.len(), s[0].suggested_packs, s[0].supplier_id.as_deref(), s[0].cost_per_pack), (1, 20, Some(kpd.as_str()), Some(2_000)));

    // Sell 10 tablets (₹30.00 at ₹3 each), paid in cash.
    let mut tx = db.begin().await.unwrap();
    let sale = pharmacy::Sale {
        patient_id: None,
        prescription_id: None,
        lines: vec![pharmacy::SaleLine { medicine_id: pcm.clone(), quantity: 10 }],
        discount_pct: 0,
        payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
    };
    let bill = pharmacy::sell(&mut tx, &sale, &owner, &main, true, 0).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(bill.total, 3_000);
    let row = sale_returns::sales(&db, "").await.unwrap().remove(0);
    let detail = sale_returns::sale(&db, &row.id).await.unwrap();
    let item = detail.items[0].id.clone();

    // Too many back, or no reason: refused.
    let mut tx = db.begin().await.unwrap();
    let back =
        |qty, shelf| ReturnIn { lines: vec![ReturnLine { sale_item_id: item.clone(), quantity: qty, to_shelf: shelf }], reason: "Doctor changed".into() };
    assert!(sale_returns::return_sale(&mut tx, &row.id, &back(11, true), &owner).await.is_err());
    assert!(sale_returns::return_sale(&mut tx, &row.id, &ReturnIn { reason: " ".into(), ..back(1, true) }, &owner).await.is_err());
    // 4 back on the shelf: ₹12 given back in cash.
    let r = sale_returns::return_sale(&mut tx, &row.id, &back(4, true), &owner).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!((r.total, r.off_due, r.refunded), (1_200, 0, 1_200));
    assert!(r.refund_no.is_some() && r.return_no.contains("/SR/"));
    assert_eq!(on_shelf(&db, &pcm).await, (44, 0));
    let (total, status): (i64, String) =
        sqlx::query_as(&db.sql("SELECT total, status FROM invoices WHERE id = ?")).bind(&bill.invoice_id).fetch_one(db.pool()).await.unwrap();
    assert_eq!((total, status.as_str()), (1_800, "paid"));

    // The other 6 come back damaged: the whole bill is given back.
    let mut tx = db.begin().await.unwrap();
    assert!(sale_returns::return_sale(&mut tx, &row.id, &back(7, true), &owner).await.is_err());
    let r = sale_returns::return_sale(&mut tx, &row.id, &back(6, false), &owner).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(r.refunded, 1_800);
    assert_eq!(on_shelf(&db, &pcm).await, (44, 6));
    let d = sale_returns::sale(&db, &row.id).await.unwrap();
    assert_eq!((d.sale.returned, d.returns.len(), d.items[0].returned_quantity), (3_000, 2, 10));
    let (total, status): (i64, String) =
        sqlx::query_as(&db.sql("SELECT total, status FROM invoices WHERE id = ?")).bind(&bill.invoice_id).fetch_one(db.pool()).await.unwrap();
    assert_eq!((total, status.as_str()), (0, "refunded"));

    // A small order (20 packs × ₹20 + 12 % = ₹448) is approved at once.
    let mut tx = db.begin().await.unwrap();
    let order = OrderIn { supplier_id: kpd.clone(), lines: vec![OrderLine { medicine_id: pcm.clone(), packs: 20, cost_per_pack: 2_000 }], notes: None };
    let small = purchasing::save(&mut tx, None, &main, &order, &owner).await.unwrap();
    assert_eq!(purchasing::submit(&mut tx, &small, &owner).await.unwrap(), "approved");
    // Above the amount it waits; the owner may approve as an administrator.
    purchasing::set_limit(&mut tx, 10_000).await.unwrap();
    let big = purchasing::save(&mut tx, None, &main, &order, &owner).await.unwrap();
    assert_eq!(purchasing::submit(&mut tx, &big, &owner).await.unwrap(), "waiting");
    assert!(purchasing::approve(&mut tx, &big, &owner, false).await.is_err(), "not one's own");
    assert!(purchasing::cancel(&mut tx, &big, "").await.is_err());
    purchasing::cancel(&mut tx, &big, "Ordered twice").await.unwrap();
    tx.commit().await.unwrap();

    // On order now counts: no suggestion while 200 are coming.
    assert!(purchasing::suggestions(&db).await.unwrap().is_empty());

    // 8 packs come against the order, then 12.
    let mut tx = db.begin().await.unwrap();
    let got = |bill: &str, packs| Receive {
        supplier_id: kpd.clone(),
        bill_no: bill.into(),
        bill_date: clinicflow_store::today(),
        lines: vec![line(packs)],
        purchase_order_id: Some(small.clone()),
    };
    stock::receive(&mut tx, &main, &got("B2", 8), &owner).await.unwrap();
    tx.commit().await.unwrap();
    let o = purchasing::order(&db, &small).await.unwrap();
    assert_eq!((o.order.status.as_str(), o.items[0].received_packs), ("partly_received", 8));
    let mut tx = db.begin().await.unwrap();
    stock::receive(&mut tx, &main, &got("B3", 12), &owner).await.unwrap();
    assert!(purchasing::cancel(&mut tx, &small, "Late").await.is_err(), "goods came");
    tx.commit().await.unwrap();
    assert_eq!(purchasing::order(&db, &small).await.unwrap().order.status, "received");
    // A cancelled order takes no goods.
    let mut tx = db.begin().await.unwrap();
    assert!(stock::receive(&mut tx, &main, &Receive { purchase_order_id: Some(big.clone()), ..got("B4", 1) }, &owner).await.is_err());
    drop(tx);
    let all = purchasing::orders(&db).await.unwrap();
    assert_eq!(all.len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}
