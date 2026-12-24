//! Port steps 9i and 1c: services with a price for each clinic, what payments cost, and who changed what. SQLite, or
//! Postgres with CF_TEST_POSTGRES.

use clinicflow_store::repo::admin::Scope;
use clinicflow_store::repo::price_list::{self, ClinicPrice, ItemIn};
use clinicflow_store::repo::{activity, billing, demo, pay_online as po};
use clinicflow_store::{Db, now_ms, today};

async fn text(db: &Db, sql: &str) -> String {
    sqlx::query_scalar(&db.sql(sql)).fetch_one(db.pool()).await.unwrap()
}

fn counter(patient: &str, service: &str, pay: Option<billing::PaymentIn>) -> billing::CounterBill {
    billing::CounterBill {
        patient_id: patient.into(),
        encounter_id: None,
        invoice_id: None,
        charges: vec![],
        extra: vec![billing::ExtraLine { service_id: service.into(), quantity: 1, practitioner_id: None }],
        packages: vec![],
        discount_pct: 0,
        credit_account_id: None,
        payment: pay,
        collect_dues: false,
    }
}

#[tokio::test]
async fn prices_fees_activity() {
    let dir = std::env::temp_dir().join(format!("cf-prices-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let open = Db::connect(&url, "test").await.unwrap();
    open.migrate_tenant().await.unwrap();
    demo::seed(&open).await.unwrap();
    let user = text(&open, "SELECT id FROM users WHERE email = 'owner@demo'").await;
    let db = open.acting(&user);
    assert!(db.same(&open));
    let clinic = text(&db, "SELECT id FROM clinics ORDER BY code LIMIT 1").await;
    let patient = text(&db, "SELECT id FROM patients ORDER BY mrn LIMIT 1").await;

    // Prices: added by the company, one clinic's own price by that clinic's administrator only.
    let boss = Scope { all: true, clinics: vec![], company_admin: true };
    let here = Scope { all: false, clinics: vec![clinic.clone()], company_admin: false };
    let there = Scope { all: false, clinics: vec!["other".into()], company_admin: false };
    let one = |name: &str, price: i64, own: Option<Option<i64>>| ItemIn {
        name: name.into(),
        category: String::new(),
        price,
        tax_rate: 0,
        hsn_sac: None,
        doctor_fee: false,
        is_active: true,
        clinics: own.map(|p| vec![ClinicPrice { clinic_id: clinic.clone(), price: p }]).unwrap_or_default(),
    };
    let save = async |scope: &Scope, id: Option<&str>, s: &ItemIn| {
        let mut tx = db.begin().await.unwrap();
        let r = price_list::save(&mut tx, scope, id, s).await;
        if r.is_ok() {
            tx.commit().await.unwrap();
        }
        r
    };
    assert!(save(&here, None, &one("Wound care", 15_000, None)).await.is_err());
    assert!(save(&boss, None, &ItemIn { tax_rate: 7, ..one("Wound care", 15_000, None) }).await.is_err());
    let id = save(&boss, None, &one("Wound care", 15_000, None)).await.unwrap();
    assert!(save(&boss, None, &one("wound CARE", 100, None)).await.is_err(), "the same name");
    let price = async |c: Option<&str>| billing::services(&db, c).await.unwrap().into_iter().find(|s| s.id == id).map(|s| s.default_price);
    save(&here, Some(&id), &one("Renamed", 1, Some(Some(20_000)))).await.unwrap();
    assert_eq!((price(None).await, price(Some(&clinic)).await), (Some(15_000), Some(20_000)), "only the clinic's price moved");
    save(&there, Some(&id), &one("x", 1, Some(Some(5)))).await.unwrap();
    assert_eq!(price(Some(&clinic)).await, Some(20_000), "not their clinic");
    let bill = async |pay: Option<billing::PaymentIn>| {
        let mut tx = db.begin().await.unwrap();
        let out = billing::counter_bill(&mut tx, &counter(&patient, &id, pay), &user, Some(&clinic), true, 20).await.unwrap();
        tx.commit().await.unwrap();
        out
    };
    let first = bill(None).await;
    assert_eq!(first.total, 20_000);
    save(&here, Some(&id), &one("x", 1, Some(None))).await.unwrap();
    assert_eq!(price(Some(&clinic)).await, Some(15_000));
    save(&here, Some(&id), &one("x", 1, Some(Some(20_000)))).await.unwrap();
    assert_eq!(price(Some(&clinic)).await, Some(20_000), "set again");
    let list = price_list::list(&db).await.unwrap();
    let consult = list.iter().find(|s| s.fixed).unwrap();
    let stop = ItemIn { is_active: false, ..one(&consult.name, consult.price, None) };
    assert!(save(&boss, Some(&consult.id), &stop).await.is_err());
    save(&boss, Some(&id), &ItemIn { is_active: false, ..one("Wound care", 15_000, None) }).await.unwrap();
    assert_eq!(price(None).await, None);
    save(&boss, Some(&id), &one("Wound care", 15_000, None)).await.unwrap();

    // Fees: a card costs the clinic; the patient pays the online fee on a link, as a bill of its own.
    let fees = |patient| billing::Fees {
        card: billing::Fee { percent: 180, fixed: 0 },
        online: billing::Fee { percent: 200, fixed: 300 },
        patient_pays_online: patient,
    };
    let set = async |f: billing::Fees| {
        let mut tx = db.begin().await.unwrap();
        let r = billing::save_fees(&mut tx, &f).await;
        tx.commit().await.unwrap();
        r
    };
    assert!(set(billing::Fees { card: billing::Fee { percent: 5_000, fixed: 0 }, ..fees(true) }).await.is_err());
    set(fees(true)).await.unwrap();
    let card = billing::PaymentIn { method: clinicflow_domain::billing::Method::Card, amount: None, tendered: None, reference: Some("slip 1".into()) };
    let receipt = bill(Some(card)).await.receipt_no.unwrap();
    let kept: i64 = sqlx::query_scalar(&db.sql("SELECT charge_amount FROM payments WHERE receipt_no = ?")).bind(&receipt).fetch_one(db.pool()).await.unwrap();
    assert_eq!(kept, 360);
    let begin = async |kind: &str| match po::begin(&db, std::slice::from_ref(&first.invoice_id), kind, Some(&user), None).await.unwrap() {
        po::Begun::New(a) => a,
        po::Begun::Again(_) => panic!("asked before"),
    };
    assert_eq!(begin("upi_qr").await.amount, 20_000, "never on UPI");
    let ask = begin("link").await;
    assert_eq!(ask.amount, 20_700);
    po::made(&db, &ask.request_id, "ext1", None, None).await.unwrap();
    let before: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM invoices").fetch_one(db.pool()).await.unwrap();
    assert!(po::settle(&db, &ask.request_id, "pay1", 20_700).await.unwrap());
    assert!(!po::settle(&db, &ask.request_id, "pay1", 20_700).await.unwrap());
    let r = po::get(&db, &ask.request_id).await.unwrap();
    assert_eq!((r.fee, r.excess), (700, 0));
    let (paid, kept): (i64, i64) = sqlx::query_as(&db.sql("SELECT amount, charge_amount FROM payments WHERE receipt_no = ?"))
        .bind(r.receipt_no.unwrap())
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!((paid, kept), (20_700, 714));
    let after: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM invoices").fetch_one(db.pool()).await.unwrap();
    let open_now: i64 = sqlx::query_scalar(&db.sql("SELECT CAST(COALESCE(SUM(balance), 0) AS BIGINT) FROM invoices WHERE id = ?"))
        .bind(&first.invoice_id)
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!((after - before, open_now), (1, 0));
    // A part of a bill by link: the fee is settled first, the rest goes on the bill.
    let third = bill(None).await;
    let part = po::Part { amount: 10_000, until: now_ms() + 900_000 };
    let po::Begun::New(ask) = po::begin(&db, std::slice::from_ref(&third.invoice_id), "link", None, Some(part)).await.unwrap() else { panic!() };
    po::made(&db, &ask.request_id, "ext3", None, None).await.unwrap();
    assert!(po::settle(&db, &ask.request_id, "pay3", ask.amount).await.unwrap());
    let q = db.sql("SELECT amount_paid FROM invoices WHERE id = ?");
    let on_bill: i64 = sqlx::query_scalar(&q).bind(&third.invoice_id).fetch_one(db.pool()).await.unwrap();
    assert_eq!((on_bill, ask.amount > 10_000), (10_000, true));
    // The bill was settled at the counter meanwhile: all of it goes back, and no fee bill is made.
    let cash = billing::PaymentIn { method: clinicflow_domain::billing::Method::Upi, amount: None, tendered: None, reference: Some("utr".into()) };
    let second = bill(None).await;
    let late = match po::begin(&db, std::slice::from_ref(&second.invoice_id), "link", None, None).await.unwrap() {
        po::Begun::New(a) => a,
        po::Begun::Again(_) => panic!(),
    };
    po::made(&db, &late.request_id, "ext2", None, None).await.unwrap();
    let mut c = counter(&patient, &id, Some(cash));
    c.collect_dues = true;
    let mut tx = db.begin().await.unwrap();
    billing::counter_bill(&mut tx, &c, &user, Some(&clinic), true, 20).await.unwrap();
    tx.commit().await.unwrap();
    assert!(po::settle(&db, &late.request_id, "pay2", late.amount).await.unwrap());
    assert_eq!(po::get(&db, &late.request_id).await.unwrap().excess, late.amount);

    // Activity: who, what, by kind, person and day; page by page.
    let f = |kind: &str, user_id: &str, day: &str| activity::Filter { kind: kind.into(), user_id: user_id.into(), day: day.into(), before: None };
    let prices = activity::list(&db, &f("prices", &user, &today())).await.unwrap();
    assert!(prices.iter().any(|e| e.what == "added service" && e.detail.contains("Wound care") && e.who.is_some()), "{prices:?}");
    assert!(prices.iter().any(|e| e.what == "changed clinic price" && e.detail == "Wound care, price ₹200.00, in use"), "{prices:?}");
    assert!(prices.iter().all(|e| e.what.contains("price") || e.what.contains("service")));
    assert!((now_ms() - prices[0].at).abs() < 60_000);
    let money = activity::list(&db, &f("money", "", "")).await.unwrap();
    assert!(money.iter().any(|e| e.what == "made bill" && e.detail.contains("₹200.00")), "{money:?}");
    assert!(activity::list(&db, &f("", &user, "2020-01-01")).await.unwrap().is_empty());
    assert!(activity::list(&db, &f("nonsense", "", "")).await.is_err());
    let all = activity::list(&db, &f("", "", "")).await.unwrap();
    let next = activity::list(&db, &activity::Filter { before: Some(all.last().unwrap().key), ..Default::default() }).await.unwrap();
    assert!(next.first().is_none_or(|e| e.key < all.last().unwrap().key));
    let _ = std::fs::remove_dir_all(dir);
}
