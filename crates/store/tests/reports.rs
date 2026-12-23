//! Port step 9a: reports agree with the bills and payments they come from, and with each other; the period before,
//! clinic limits. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::booking::add_days;
use clinicflow_domain::report::{Cell, Table};
use clinicflow_store::repo::reports::{self, Period};
use clinicflow_store::repo::{demo, sale_returns};
use clinicflow_store::{Db, StoreError, today};

fn total(t: &Table, label: &str) -> i64 {
    let i = t.columns.iter().position(|c| c.label == label).unwrap_or_else(|| panic!("no column {label}"));
    match t.totals.get(i) {
        Some(Cell::Number(n)) => *n,
        _ => 0,
    }
}

async fn one(db: &Db, sql: &str) -> i64 {
    sqlx::query_scalar(&db.sql(sql)).fetch_one(db.pool()).await.unwrap()
}

#[tokio::test]
async fn reports_add_up() {
    let dir = std::env::temp_dir().join(format!("cf-reports-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();

    // Limits: dates the right way round, a year at most, only one's own clinics.
    let main: String = sqlx::query_scalar("SELECT id FROM clinics ORDER BY name LIMIT 1").fetch_one(db.pool()).await.unwrap();
    assert!(Period::new("2026-02-01", "2026-01-01", None, &None).is_err());
    assert!(Period::new("2024-01-01", "2026-01-01", None, &None).is_err());
    assert!(Period::new("", "2026-01-01", None, &None).is_err());
    let own = Some(vec![main.clone()]);
    assert_eq!(Period::new("2026-01-01", "2026-01-31", None, &own).unwrap().clinic.as_deref(), Some(main.as_str()), "never every clinic");
    assert!(matches!(Period::new("2026-01-01", "2026-01-31", Some("other"), &own), Err(StoreError::NotFound)));
    let b = Period::new("2026-03-01", "2026-03-31", None, &None).unwrap().before();
    assert_eq!((b.from.as_str(), b.to.as_str()), ("2026-01-29", "2026-02-28"));

    let p = Period::new(&add_days(&today(), -300).unwrap(), &today(), None, &None).unwrap();
    // A pharmacy sale partly returned, so negative lines are in the sums (the demo may have none).
    let sale: Option<(String, String)> =
        sqlx::query_as("SELECT s.id, i.id FROM sales s JOIN sale_items i ON i.sale_id = s.id LIMIT 1").fetch_optional(db.pool()).await.unwrap();
    if let Some((id, item)) = sale {
        let r =
            sale_returns::ReturnIn { lines: vec![sale_returns::ReturnLine { sale_item_id: item, quantity: 1, to_shelf: true }], reason: "Not needed".into() };
        let mut tx = db.begin().await.unwrap();
        sale_returns::return_sale(&mut tx, &id, &r, "u1").await.unwrap();
        tx.commit().await.unwrap();
    }

    let bills = "FROM invoices WHERE status NOT IN ('draft', 'void') AND deleted_at IS NULL";
    let billed = one(&db, &format!("SELECT CAST(COALESCE(SUM(total), 0) AS BIGINT) {bills}")).await;
    let rounding = one(&db, &format!("SELECT CAST(COALESCE(SUM(rounding), 0) AS BIGINT) {bills}")).await;
    assert!(billed > 0, "the demo has bills");
    let gst = reports::table(&db, "gst", &p).await.unwrap();
    assert_eq!(total(&gst, "Total") + rounding, billed, "GST report + rounding = the bills");
    assert_eq!(total(&gst, "Before GST") + total(&gst, "GST"), total(&gst, "Total"));
    assert_eq!(total(&gst, "CGST") + total(&gst, "SGST"), total(&gst, "GST"));
    let (services, medicines) = (reports::table(&db, "services", &p).await.unwrap(), reports::table(&db, "medicines", &p).await.unwrap());
    assert_eq!(total(&services, "Amount") + total(&medicines, "Sold for"), total(&gst, "Total"), "services + medicines = everything");
    assert!(total(&medicines, "On shelf now") > 0);

    let s = reports::summary(&db, &p).await.unwrap();
    let figure = |l: &str| s.figures.iter().find(|f| f.label == l).unwrap().value;
    assert_eq!(figure("Billed"), Some(billed));
    let visits = one(&db, "SELECT CAST(COUNT(*) AS BIGINT) FROM encounters WHERE status <> 'cancelled' AND deleted_at IS NULL").await;
    assert_eq!(figure("Visits"), Some(visits));
    let paid = one(&db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM payments WHERE status = 'completed'").await;
    let back = one(&db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM refunds").await;
    assert_eq!(figure("Received, less refunds"), Some(paid - back));
    let days = reports::table(&db, "days", &p).await.unwrap();
    assert_eq!((total(&days, "Visits"), total(&days, "Received")), (visits, paid - back));
    assert_eq!(days.rows.len(), 301, "quiet days are listed too");
    let doctors = reports::table(&db, "doctors", &p).await.unwrap();
    assert_eq!(total(&doctors, "Visits"), visits);
    let bought = one(&db, "SELECT CAST(COALESCE(SUM(total), 0) AS BIGINT) FROM goods_receipts").await;
    assert_eq!(total(&reports::table(&db, "purchases", &p).await.unwrap(), "Total"), bought);
    let off = one(&db, &format!("SELECT CAST(COALESCE(SUM(discount_total), 0) AS BIGINT) {bills}")).await;
    assert_eq!(total(&reports::table(&db, "discounts", &p).await.unwrap(), "Discount"), off);

    // Clinics add up to the whole; a clinic that is not there has nothing.
    let mut sum = 0;
    for c in reports::clinics(&db, &None).await.unwrap().clinics {
        let p = Period { clinic: Some(c.id), ..p.clone() };
        sum += total(&reports::table(&db, "gst", &p).await.unwrap(), "Total");
    }
    assert_eq!(sum, total(&gst, "Total"));
    assert!(reports::table(&db, "salaries", &p).await.is_err());
    let _ = std::fs::remove_dir_all(dir);
}
