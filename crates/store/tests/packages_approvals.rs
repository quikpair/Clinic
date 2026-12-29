//! Port step 7d on the demo clinic: a health package billed at the counter (one line per service, the price shared
//! by list price), and a refund above the limit asked for, approved by someone else, then given back.
//! SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_domain::billing::Method;
use clinicflow_store::Db;
use clinicflow_store::repo::approvals;
use clinicflow_store::repo::bills::{self, RefundIn};
use clinicflow_store::repo::packages::{self, ItemIn, PackageIn};
use clinicflow_store::repo::{billing, demo, lab, radiology};

#[tokio::test]
async fn package_bill_and_refund_approval() {
    let dir = std::env::temp_dir().join(format!("cf-pkg-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = clinicflow_store::testing::database_url(&dir, "t").await.unwrap();
    let db = Db::connect(&url, "test").await.unwrap();
    db.migrate_tenant().await.unwrap();
    demo::seed(&db).await.unwrap();
    demo::top_up(&db).await.unwrap();
    let one = |q: String| {
        let db = db.clone();
        async move { sqlx::query_scalar::<_, String>(&db.sql(&q)).fetch_one(db.pool()).await.unwrap() }
    };
    let desk = one("SELECT id FROM users WHERE email = 'reception@demo'".into()).await;
    let accounts = one("SELECT id FROM users WHERE email = 'accounts@demo'".into()).await;
    lab::provision(&db).await.unwrap();
    radiology::catalog(&db).await.unwrap();
    let waiting = lab::worklist(&db, "collect", None).await.unwrap().1.len();
    let to_book = radiology::worklist(&db, "book", None).await.unwrap().1.len();
    let cbc = one("SELECT id FROM services WHERE code = 'LAB-CBC'".into()).await;
    let lipid = one("SELECT id FROM services WHERE code = 'LAB-LIPID'".into()).await;

    // A package of CBC (₹300) and lipid profile (₹500) at ₹750.
    let pkg = |name: &str, price| PackageIn {
        name: name.into(),
        price,
        items: vec![ItemIn { service_id: cbc.clone(), quantity: 1 }, ItemIn { service_id: lipid.clone(), quantity: 1 }],
        is_active: true,
        clinic_ids: None,
    };
    let mut tx = db.begin().await.unwrap();
    assert!(packages::save(&mut tx, None, &PackageIn { items: vec![], ..pkg("Empty", 100) }, &desk).await.is_err());
    let id = packages::save(&mut tx, None, &pkg("Lipid check", 75_000), &desk).await.unwrap();
    assert!(packages::save(&mut tx, None, &pkg("lipid CHECK", 70_000), &desk).await.is_err(), "same name");
    tx.commit().await.unwrap();
    let list = packages::list(&db, Some("any")).await.unwrap();
    assert_eq!((list[0].price, list[0].list_total, list[0].items.len()), (75_000, 80_000, 2));

    // Only at one clinic: other counters do not list it. Saved again without clinics, that stays; then everywhere.
    let clinic = one("SELECT id FROM clinics ORDER BY name LIMIT 1".into()).await;
    let at = |c: Option<Vec<String>>| PackageIn { clinic_ids: c, ..pkg("Lipid check", 75_000) };
    let mut tx = db.begin().await.unwrap();
    assert!(packages::save(&mut tx, Some(&id), &at(Some(vec!["nowhere".into()])), &desk).await.is_err());
    packages::save(&mut tx, Some(&id), &at(Some(vec![clinic.clone()])), &desk).await.unwrap();
    packages::save(&mut tx, Some(&id), &at(None), &desk).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(packages::list(&db, Some(&clinic)).await.unwrap()[0].clinic_ids, std::slice::from_ref(&clinic));
    assert!(packages::list(&db, Some("other")).await.unwrap().is_empty());
    assert_eq!(packages::list(&db, None).await.unwrap().len(), 1);
    let mut tx = db.begin().await.unwrap();
    packages::save(&mut tx, Some(&id), &at(Some(vec![])), &desk).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(packages::list(&db, Some("other")).await.unwrap().len(), 1);

    // Joseph is billed the package with his visit, in cash.
    let ready = billing::ready_to_bill(&db, None).await.unwrap();
    let joseph = ready.iter().find(|r| r.patient_name == "Joseph Varghese").unwrap();
    let mut tx = db.begin().await.unwrap();
    let out = billing::counter_bill(
        &mut tx,
        &billing::CounterBill {
            patient_id: joseph.patient_id.clone(),
            encounter_id: Some(joseph.encounter_id.clone()),
            invoice_id: Some(joseph.invoice_id.clone()),
            charges: joseph.items.iter().map(|c| billing::ChargeQty { id: c.id.clone(), quantity: c.quantity }).collect(),
            extra: vec![],
            packages: vec![billing::PackageLine { package_id: id.clone(), practitioner_id: None }],
            discount_pct: 0,
            credit_account_id: None,
            payment: Some(billing::PaymentIn { method: Method::Cash, amount: None, tendered: None, reference: None }),
            collect_dues: false,
        },
        &desk,
        None,
        false,
        20,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    // The package's tests are on the lab's list, on this bill and not charged again; the scan desk has nothing.
    let cards = lab::worklist(&db, "collect", None).await.unwrap().1;
    assert_eq!(cards.len(), waiting + 1);
    let card = cards.iter().find(|c| c.tests.as_deref().is_some_and(|t| t.contains("Lipid profile"))).unwrap();
    let o = lab::order(&db, &card.id).await.unwrap();
    assert_eq!((o.items.len(), o.source.as_str(), o.bill_total, o.clinical_notes.as_deref()), (2, "package", Some(out.total), Some("Lipid check")));
    assert_eq!(radiology::worklist(&db, "book", None).await.unwrap().1.len(), to_book);
    let parts: Vec<(i64, i64)> =
        sqlx::query_as(&db.sql("SELECT unit_price, quantity FROM invoice_items WHERE invoice_id = ? AND health_package_id = ? ORDER BY sort"))
            .bind(&out.invoice_id)
            .bind(&id)
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(parts, vec![(28_125, 1), (46_875, 1)], "₹750 shared 3 : 5 by list price");

    // A stopped package cannot be billed.
    let mut tx = db.begin().await.unwrap();
    packages::save(&mut tx, Some(&id), &PackageIn { is_active: false, ..pkg("Lipid check", 75_000) }, &desk).await.unwrap();
    tx.commit().await.unwrap();
    assert!(packages::list(&db, Some("any")).await.unwrap().is_empty());

    // Refunds above ₹500 need approval: the desk asks, cannot approve its own, the accountant approves, the desk gives back.
    let mut tx = db.begin().await.unwrap();
    approvals::set_limit(&mut tx, 50_000).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(approvals::limit(&db).await.unwrap(), 50_000);
    let back = |amount| RefundIn { amount, method: Method::Cash, reason: "Package tests not done".into(), reference: None };
    let mut tx = db.begin().await.unwrap();
    assert!(approvals::request(&mut tx, &out.invoice_id, &back(out.total + 1), &desk).await.is_err());
    let req = approvals::request(&mut tx, &out.invoice_id, &back(75_000), &desk).await.unwrap();
    assert!(approvals::request(&mut tx, &out.invoice_id, &back(out.total - 70_000), &desk).await.is_err(), "the waiting request counts");
    assert!(approvals::decide(&mut tx, &req, true, None, &desk, false).await.is_err(), "not your own");
    assert!(approvals::complete(&mut tx, &req, &desk).await.is_err(), "not approved yet");
    assert!(approvals::decide(&mut tx, &req, false, None, &accounts, false).await.is_err(), "a rejection needs a reason");
    approvals::decide(&mut tx, &req, true, None, &accounts, false).await.unwrap();
    assert!(approvals::decide(&mut tx, &req, false, Some("no"), &accounts, false).await.is_err(), "already decided");
    let r = approvals::complete(&mut tx, &req, &desk).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(r.amount, 75_000);
    let bill = bills::bill(&db, &out.invoice_id).await.unwrap();
    assert_eq!((bill.row.amount_refunded, bill.approval_above), (75_000, 50_000));
    assert_eq!(bill.approvals[0].status, "completed");
    assert_eq!(bill.approvals[0].refund_no.as_deref(), Some(r.refund_no.as_str()));

    // A second request is withdrawn.
    let mut tx = db.begin().await.unwrap();
    let req2 = approvals::request(&mut tx, &out.invoice_id, &back(out.total - 75_000), &desk).await.unwrap();
    approvals::cancel(&mut tx, &req2).await.unwrap();
    assert!(approvals::cancel(&mut tx, &req2).await.is_err());
    tx.commit().await.unwrap();
    let all = approvals::list(&db).await.unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|a| a.status != "pending"));

    // A bill nobody paid is made void: the tests waiting on it are cancelled too. The lab can also cancel its own.
    let sell = billing::CounterBill {
        patient_id: joseph.patient_id.clone(),
        encounter_id: None,
        invoice_id: None,
        charges: vec![],
        extra: vec![],
        packages: vec![billing::PackageLine { package_id: id.clone(), practitioner_id: None }],
        discount_pct: 0,
        credit_account_id: None,
        payment: None,
        collect_dues: false,
    };
    let mut tx = db.begin().await.unwrap();
    packages::save(&mut tx, Some(&id), &pkg("Lipid check", 75_000), &desk).await.unwrap();
    let a = billing::counter_bill(&mut tx, &sell, &desk, None, false, 20).await.unwrap();
    billing::counter_bill(&mut tx, &sell, &desk, None, false, 20).await.unwrap();
    tx.commit().await.unwrap();
    let before = lab::worklist(&db, "collect", None).await.unwrap().1;
    let mut tx = db.begin().await.unwrap();
    bills::void(&mut tx, &a.invoice_id, "Changed their mind").await.unwrap();
    tx.commit().await.unwrap();
    let after = lab::worklist(&db, "collect", None).await.unwrap().1;
    assert_eq!(after.len(), before.len() - 1);
    assert!(lab::cancel(&db, &after[0].id, " ").await.is_err());
    lab::cancel(&db, &after[0].id, "Patient declined").await.unwrap();
    assert!(lab::cancel(&db, &after[0].id, "Again").await.is_err());
    assert_eq!(lab::worklist(&db, "collect", None).await.unwrap().1.len(), after.len() - 1);
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}
