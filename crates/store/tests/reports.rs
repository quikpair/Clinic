//! Port step 9a: reports agree with the bills and payments they come from, and with each other; the period before,
//! clinic limits. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::booking::add_days;
use clinicflow_domain::report::{Cell, Table};
use clinicflow_store::repo::reports::{self, Period};
use clinicflow_store::repo::{demo, sale_returns, stock};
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
    pharmacy(&db, &p, &main).await;
    more(&db, &p, &main).await;
    flow(&db, &p).await;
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

/// The reports beyond today's app: each agrees with the records it comes from.
async fn more(db: &Db, p: &Period, clinic: &str) {
    let get = async |k: &str| reports::table(db, k, p).await.unwrap_or_else(|e| panic!("{k}: {e}"));
    let cell = |t: &Table, row: &str, col: usize| t.rows.iter().find(|r| r[0] == Cell::Text(row.into())).map(|r| r[col].clone());
    let run = async |sql: &str| {
        sqlx::query(&db.sql(sql)).execute(db.pool()).await.unwrap();
    };
    let now = clinicflow_store::now_ms();

    // The same patients and visits, however they are grouped.
    let visits = one(db, "SELECT CAST(COUNT(*) AS BIGINT) FROM encounters WHERE status <> 'cancelled' AND deleted_at IS NULL").await;
    let people = one(db, "SELECT CAST(COUNT(DISTINCT patient_id) AS BIGINT) FROM encounters WHERE status <> 'cancelled' AND deleted_at IS NULL").await;
    let list = get("patients").await;
    assert_eq!((list.rows.len() as i64, total(&list, "Visits")), (people, visits));
    for k in ["groups", "areas"] {
        let t = get(k).await;
        assert_eq!((total(&t, "Patients"), total(&t, "Visits")), (people, visits), "{k}");
    }
    let g = get("groups").await;
    assert_eq!(total(&g, "New") + total(&g, "Returning"), people);

    // One visit with a diagnosis typed two ways.
    let (visit, patient): (String, String) =
        sqlx::query_as("SELECT id, patient_id FROM encounters WHERE status <> 'cancelled' ORDER BY id LIMIT 1").fetch_one(db.pool()).await.unwrap();
    for (id, text) in [("dx1", "Zeta fever"), ("dx2", "zeta Fever ")] {
        run(&format!(
            "INSERT INTO conditions (id, patient_id, encounter_id, code, text, category, clinical_status, is_primary, created_at, version, updated_at, updated_by_device) \
             VALUES ('{id}', '{patient}', '{visit}', 'Z1', '{text}', 'encounter-diagnosis', 'active', 0, {now}, 1, {now}, 't')"
        ))
        .await;
    }
    let dx = get("diagnoses").await;
    assert_eq!((cell(&dx, "Zeta fever", 2), cell(&dx, "Zeta fever", 3)), (Some(Cell::Number(1)), Some(Cell::Number(2))));

    // Every booking is somewhere.
    let b = get("bookings").await;
    let booked =
        one(db, "SELECT CAST(COUNT(*) AS BIGINT) FROM appointments WHERE status NOT IN ('rescheduled', 'pending_payment') AND deleted_at IS NULL").await;
    let future = one(db, &format!("SELECT CAST(COUNT(*) AS BIGINT) FROM appointments WHERE status NOT IN ('rescheduled', 'pending_payment') AND deleted_at IS NULL AND starts_at > '{}T23:59'", p.to)).await;
    assert_eq!(total(&b, "Booked"), booked - future);
    assert_eq!(["Came", "Did not come", "Not checked in", "Cancelled"].map(|c| total(&b, c)).iter().sum::<i64>(), total(&b, "Booked"));

    // Lab and scans: one of each, reported after an hour.
    let hour = 3_600_000;
    let test = "zeta";
    let before = total(&get("lab").await, "Tests");
    let at = now - 2 * hour;
    run(&format!(
        "INSERT INTO lab_orders (id, clinic_id, patient_id, order_no, source, priority, status, registered_at, created_at, version, updated_at, updated_by_device) \
         VALUES ('lo1', '{clinic}', '{patient}', 'L-T1', 'walk_in', 'routine', 'reported', {at}, {at}, 1, {at}, 't')"
    ))
    .await;
    run(&format!(
        "INSERT INTO lab_order_items (id, lab_order_id, lab_test_id, display, status, price, sort, version, updated_at, updated_by_device) \
         VALUES ('li1', 'lo1', '{test}', 'Zeta test', 'verified', 25000, 1, 1, {at}, 't')"
    ))
    .await;
    run(&format!(
        "INSERT INTO lab_results (id, lab_order_id, lab_order_item_id, lab_test_id, flag, status, version, updated_at, updated_by_device) \
         VALUES ('lr1', 'lo1', 'li1', '{test}', 'H', 'verified', 1, {at}, 't')"
    ))
    .await;
    run(&format!(
        "INSERT INTO lab_reports (id, clinic_id, lab_order_id, patient_id, report_version, status, snapshot, released_at, version, updated_at, updated_by_device) \
         VALUES ('lp1', '{clinic}', 'lo1', '{patient}', 1, 'final', '{{}}', {}, 1, {at}, 't')",
        at + hour
    ))
    .await;
    let t = get("lab").await;
    assert_eq!(total(&t, "Tests"), before + 1);
    let mine = t.rows.iter().find(|r| r[0] == Cell::Text("Zeta test".into())).unwrap();
    assert!(matches!((&mine[2], &mine[3]), (Cell::Number(r), Cell::Number(a)) if *r >= 1 && *a >= 1), "{mine:?}");
    if before == 0 {
        assert_eq!(mine[1..].to_vec(), [1, 1, 1, 60, 25_000].map(Cell::Number));
    }
    let exams = one(db, "SELECT CAST(COUNT(*) AS BIGINT) FROM scan_exams WHERE status <> 'cancelled' AND deleted_at IS NULL").await;
    assert_eq!(total(&get("scans").await, "Asked for"), exams);

    // Stock at cost is every unit in the store; clinics add up.
    let cost = one(db, "SELECT CAST(COALESCE(SUM((s.qty_available + s.qty_reserved + s.qty_damaged + s.qty_quarantine) * b.purchase_price), 0) AS BIGINT) FROM stock s JOIN stock_batches b ON b.id = s.batch_id WHERE s.deleted_at IS NULL").await;
    assert!(cost > 0);
    assert_eq!(total(&get("stock").await, "Value at cost"), cost);
    get("reorder").await;
    let made = get("medicine_profit").await;
    assert_eq!(total(&made, "Sold for, before GST") - total(&made, "Cost"), total(&made, "Profit"));
    let sold = one(db, "SELECT CAST(COALESCE(SUM(l.total - l.tax_amount), 0) AS BIGINT) FROM invoice_items l JOIN invoices i ON i.id = l.invoice_id WHERE l.medicine_id IS NOT NULL AND l.deleted_at IS NULL AND i.deleted_at IS NULL AND i.status NOT IN ('draft', 'void')").await;
    assert_eq!(total(&made, "Sold for, before GST"), sold);

    // The register has the H1 sales and no others.
    let lines = one(db, "SELECT CAST(COUNT(*) AS BIGINT) FROM sale_items").await;
    let old: Vec<(String, String)> = sqlx::query_as("SELECT id, schedule FROM medicines").fetch_all(db.pool()).await.unwrap();
    run("UPDATE medicines SET schedule = 'h'").await;
    assert!(get("h1").await.rows.is_empty(), "Schedule H is not in it");
    run("UPDATE medicines SET schedule = 'h1'").await;
    assert_eq!(get("h1").await.rows.len() as i64, lines);
    for (id, schedule) in old {
        sqlx::query(&db.sql("UPDATE medicines SET schedule = ? WHERE id = ?")).bind(schedule).bind(id).execute(db.pool()).await.unwrap();
    }

    // Money: tea from the drawer, rent from the bank, a supplier paid; money the owner put in and a move between accounts are neither.
    let earlier = total(&get("expenses").await, "Amount");
    let left = |t: &Table| match t.totals.last() {
        Some(Cell::Number(n)) => *n,
        x => panic!("{x:?}"),
    };
    let had = left(&get("profit").await);
    run(&format!(
        "INSERT INTO expenses (id, clinic_id, category, amount, note, spent_by, spent_at, version, updated_at, updated_by_device) VALUES ('x1', '{clinic}', 'Tea', 12000, 'Milk', 'u1', {now}, 1, {now}, 't')"
    ))
    .await;
    for (id, from, to, amount, note) in
        [("m1", "'bank'", "NULL", 2_000_000, "Rent"), ("m2", "NULL", "'bank'", 9_000_000, "Owner"), ("m3", "'cash'", "'bank'", 500_000, "Deposit")]
    {
        run(&format!(
            "INSERT INTO account_moves (id, from_account_id, to_account_id, amount, note, moved_by, moved_at, version, updated_at, updated_by_device) VALUES ('{id}', {from}, {to}, {amount}, '{note}', 'u1', {now}, 1, {now}, 't')"
        ))
        .await;
    }
    let supplier: String = sqlx::query_scalar("SELECT id FROM suppliers LIMIT 1").fetch_one(db.pool()).await.unwrap();
    run(&format!(
        "INSERT INTO supplier_ledger_entries (id, supplier_id, kind, amount, method, entry_date, created_at, version, updated_at, updated_by_device) VALUES ('s1', '{supplier}', 'payment', -300000, 'bank', '{}', {now}, 1, {now}, 't')",
        today()
    ))
    .await;
    assert_eq!(total(&get("expenses").await, "Amount"), earlier + 2_012_000);
    let whole = get("profit").await;
    assert_eq!(left(&whole), had - 2_312_000);
    // It is what the accounts gained, but for money put in and moves between accounts.
    let paid = one(db, "SELECT CAST(COALESCE(SUM(amount - charge_amount), 0) AS BIGINT) FROM payments WHERE status = 'completed'").await;
    let back = one(db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM refunds").await;
    let out = one(db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM expenses").await
        + one(db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM payouts").await;
    let suppliers = one(db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM supplier_ledger_entries WHERE kind = 'payment'").await;
    assert_eq!(left(&whole), paid - back - out + suppliers - 2_000_000);
    // One clinic does not see what the company pays.
    let own = Period { clinic: Some(clinic.into()), ..p.clone() };
    let t = reports::table(db, "profit", &own).await.unwrap();
    assert!(cell(&t, "Paid to suppliers", 1).is_none() && cell(&t, "Other money paid out", 1).is_none() && cell(&t, "Expenses and petty cash", 1).is_some());
    assert_eq!((&whole.totals[0], &t.totals[0]), (&Cell::Text("Profit or loss".into()), &Cell::Text("Left, before suppliers".into())));
    assert!(!reports::table(db, "expenses", &own).await.unwrap().rows.iter().any(|r| r[2] == Cell::Text("Rent".into())));
    // A column for each month, the year's end included, then the total.
    let year = Period { from: "2025-11-15".into(), to: "2026-02-03".into(), clinic: None };
    let t = reports::table(db, "profit", &year).await.unwrap();
    assert_eq!(t.columns.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["", "Nov 2025", "Dec 2025", "Jan 2026", "Feb 2026", "Total"]);

    // Staff: what they collected is every payment that has a name, less what they gave back.
    let named =
        one(db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM payments WHERE status = 'completed' AND collected_by_user_id IN (SELECT id FROM users)")
            .await;
    let given = one(db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM refunds WHERE refunded_by IN (SELECT id FROM users)").await;
    assert_eq!(total(&get("work").await, "Collected, less refunds"), named - given);
}

/// Two visits today with known times; the demo's own are moved out of the way.
async fn flow(db: &Db, p: &Period) {
    let day = Period { from: today(), to: today(), ..p.clone() };
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM encounters WHERE status <> 'cancelled' ORDER BY id").fetch_all(db.pool()).await.unwrap();
    sqlx::query("UPDATE encounters SET arrived_at = NULL, started_at = NULL, ended_at = NULL").execute(db.pool()).await.unwrap();
    let at = clinicflow_store::now_ms();
    // The second one's doctor pressed Finish the next day: that span is left out.
    for (id, wait, with) in [(&ids[0], 10, 5), (&ids[1], 30, 20 * 60)] {
        let q = db.sql("UPDATE encounters SET visit_date = ?, arrived_at = ?, started_at = ?, ended_at = ? WHERE id = ?");
        let (start, end) = (at + wait * 60_000, at + (wait + with) * 60_000);
        sqlx::query(&q).bind(today()).bind(at).bind(start).bind(end).bind(id).execute(db.pool()).await.unwrap();
    }
    let t = reports::table(db, "flow", &day).await.unwrap();
    let row = |l: &str| t.rows.iter().find(|r| r[0] == Cell::Text(l.into())).unwrap()[1..].to_vec();
    assert_eq!(row("Check-in to doctor"), [2, 20, 30, 30].map(Cell::Number));
    assert_eq!(row("With the doctor"), [1, 5, 5, 5].map(Cell::Number));
    // Both came in the same hour, in India's time.
    let q = db.sql("UPDATE encounters SET arrived_at = ?, started_at = ? WHERE id = ?");
    // Friday 25 December 2026, 10:05 and 10:50 in the morning.
    let ten = 1_798_173_300_000_i64;
    for (id, at, wait) in [(&ids[0], ten, 10), (&ids[1], ten + 45 * 60_000, 30)] {
        sqlx::query(&q).bind(at).bind(at + wait * 60_000).bind(id).execute(db.pool()).await.unwrap();
    }
    let t = reports::table(db, "hours", &day).await.unwrap();
    assert_eq!(t.rows, [vec![Cell::Text("Friday".into()), Cell::Text("10 am to 11 am".into()), Cell::Number(2), Cell::Number(20)]]);
    assert!(t.note.starts_with("Most patients: Friday, 10 am to 11 am (2)."), "{}", t.note);
    let nowhere = Period { clinic: Some("other".into()), ..day };
    assert!(reports::table(db, "flow", &nowhere).await.unwrap().rows.is_empty());
}

/// Goods in and back, corrections, customer returns and what suppliers are owed.
async fn pharmacy(db: &Db, p: &Period, clinic: &str) {
    let medicine: String = sqlx::query_scalar("SELECT id FROM medicines ORDER BY name LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let supplier = stock::add_supplier(&mut tx, &serde_json::from_value(serde_json::json!({"name": "Zeta Pharma"})).unwrap()).await.unwrap();
    let bill = serde_json::json!({"supplier_id": supplier, "bill_no": "Z1", "bill_date": add_days(&today(), -45).unwrap(),
        "lines": [{"medicine_id": medicine, "batch_no": "ZZ1", "expiry": "2030-01", "packs": 10, "cost_per_pack": 5_000, "mrp_per_pack": 9_000}]});
    let got = stock::receive(&mut tx, clinic, &serde_json::from_value(bill).unwrap(), "u1").await.unwrap();
    let (batch, cost): (String, i64) =
        sqlx::query_as("SELECT id, purchase_price FROM stock_batches WHERE batch_no = 'ZZ1'").fetch_one(&mut *tx.tx).await.unwrap();
    for (action, qty) in [("damage", 3), ("write_off", 3), ("expired", 2), ("count", -1), ("quarantine", 5), ("release", 5)] {
        stock::adjust(&mut tx, clinic, &stock::Adjust { batch_id: batch.clone(), action: action.into(), qty, reason: "Checked".into() }, "u1").await.unwrap();
    }
    let back = stock::ReturnIn {
        credit_note_no: Some("CN1".into()),
        reason: None,
        lines: vec![stock::ReturnLine { batch_id: batch, from: "available".into(), qty: 4 }],
    };
    let credit = stock::return_goods(&mut tx, clinic, &supplier, &back, "u1").await.unwrap();
    tx.commit().await.unwrap();

    let corrections = reports::table(db, "corrections", p).await.unwrap();
    assert_eq!(corrections.rows.len(), 6, "one line each, though damage moves two counts");
    assert_eq!(total(&corrections, "Lost at cost"), 6 * cost, "3 damaged, 2 expired, 1 missing");

    let bought = one(db, "SELECT CAST(COALESCE(SUM(total), 0) AS BIGINT) FROM goods_receipts").await;
    let purchases = reports::table(db, "purchases", p).await.unwrap();
    assert_eq!(total(&purchases, "Total"), bought - credit);
    let sent = purchases.rows.iter().find(|r| r[2] == Cell::Text("CN1".into())).unwrap();
    assert_eq!((&sent[4], &sent[6]), (&Cell::Number(-4 * cost), &Cell::Number(-credit)));
    // Each clinic sees its own goods sent back.
    let clinics: Vec<String> = sqlx::query_scalar("SELECT id FROM clinics").fetch_all(db.pool()).await.unwrap();
    let mut each = 0;
    for c in clinics {
        each += total(&reports::table(db, "purchases", &Period { clinic: Some(c), ..p.clone() }).await.unwrap(), "Total");
    }
    assert_eq!(each, bought - credit);

    let dues = reports::table(db, "suppliers", p).await.unwrap();
    assert_eq!(total(&dues, "Owed"), one(db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM supplier_ledger_entries").await);
    let zeta = dues.rows.iter().find(|r| r[0] == Cell::Text("Zeta Pharma".into())).unwrap();
    let left = Cell::Number(got.total - credit);
    assert_eq!((&zeta[1], &zeta[2], &zeta[3]), (&left, &Cell::Number(0), &left), "45 days old");
    // Before the bill nothing was owed to them.
    let then = Period { to: add_days(&today(), -60).unwrap(), ..p.clone() };
    assert!(!reports::table(db, "suppliers", &then).await.unwrap().rows.iter().any(|r| r[0] == zeta[0]));

    let returned = one(db, "SELECT CAST(COALESCE(SUM(amount), 0) AS BIGINT) FROM sale_return_items").await;
    assert_eq!(total(&reports::table(db, "returns", p).await.unwrap(), "Amount"), returned);
}
