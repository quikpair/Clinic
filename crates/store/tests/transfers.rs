//! Port step 7f: stock asked for, approved, sent (earliest expiry first, across batches) and received short at another
//! clinic; who may do what; cancelling; and stock on the way counted as coming. SQLite, or Postgres with
//! CF_TEST_POSTGRES.

use clinicflow_domain::roles::Role;
use clinicflow_store::Db;
use clinicflow_store::repo::stock::{self, NewMedicine, Receive as Goods, ReceiveLine, SupplierIn};
use clinicflow_store::repo::transfers::{self, Line, Receive, TransferIn, Who};
use clinicflow_store::repo::{auth, central, notifications, purchasing, setup};
use std::collections::BTreeMap;

async fn shelf(db: &Db, clinic: &str, med: &str) -> i64 {
    stock::shelf(db, clinic, "", "all").await.unwrap().rows.into_iter().find(|r| r.id == med).unwrap().on_shelf
}

#[tokio::test]
async fn between_clinics() {
    let dir = std::env::temp_dir().join(format!("cf-trf-{}", clinicflow_domain::new_id()));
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
    // A second and a third clinic like the first.
    let cols: Vec<String> = clinicflow_store::sync::tables(&db).await.unwrap()["clinics"].cols.iter().map(|(c, _)| format!("\"{c}\"")).collect();
    let mut others = vec![];
    for (code, name) in [("BR2", "Branch"), ("BR3", "Third")] {
        let id = clinicflow_domain::new_id();
        let pick: Vec<String> = cols
            .iter()
            .map(|c| match c.as_str() {
                "\"id\"" => format!("'{id}'"),
                "\"code\"" => format!("'{code}'"),
                "\"name\"" => format!("'{name}'"),
                c => c.to_string(),
            })
            .collect();
        sqlx::query(&db.sql(&format!("INSERT INTO clinics ({}) SELECT {} FROM clinics WHERE id = ?", cols.join(", "), pick.join(", "))))
            .bind(&main)
            .execute(db.pool())
            .await
            .unwrap();
        others.push(id);
    }
    let (branch, third) = (others[0].clone(), others[1].clone());

    // Staff at each clinic, to see who is told.
    let mut tx = db.begin().await.unwrap();
    let mut staff = vec![];
    for (email, role, clinic) in [
        ("head@main", Role::PharmacyManager, &main),
        ("ph@main", Role::Pharmacist, &main),
        ("ph@branch", Role::Pharmacist, &branch),
        ("head@third", Role::PharmacyManager, &third),
    ] {
        staff.push(auth::create_user(&mut tx, email, email, role, "pass-word-1", Some(clinic)).await.unwrap());
    }
    tx.commit().await.unwrap();

    let year = clinicflow_store::today()[..4].parse::<i32>().unwrap();
    let mut tx = db.begin().await.unwrap();
    let new = serde_json::json!({"name": "Paracetamol 650 mg", "pack_size": 10, "reorder_level": 50, "mrp_per_pack": 3_000});
    let pcm = stock::add_medicine(&mut tx, &serde_json::from_value::<NewMedicine>(new).unwrap()).await.unwrap();
    let kpd = stock::add_supplier(&mut tx, &SupplierIn { name: "Kerala Pharma".into(), gstin: None, phone: None, address: None }).await.unwrap();
    let line = |batch: &str, y: i32, packs| ReceiveLine {
        medicine_id: pcm.clone(),
        batch_no: batch.into(),
        expiry: format!("{y}-11"),
        packs,
        free_packs: 0,
        cost_per_pack: 2_000,
        mrp_per_pack: 3_000,
    };
    let lines = vec![line("LATE", year + 2, 5), line("SOON", year + 1, 2)];
    let goods = Goods { supplier_id: kpd, bill_no: "B1".into(), bill_date: clinicflow_store::today(), lines, purchase_order_id: None };
    stock::receive(&mut tx, &main, &goods, &owner).await.unwrap();
    tx.commit().await.unwrap();

    let pharmacist = |clinic| Who { user_id: &owner, clinic: Some(clinic), approver: false };
    let manager = |clinic| Who { user_id: &owner, clinic: Some(clinic), approver: true };
    let ask = |from: &str, to: &str, quantity| TransferIn {
        from_clinic_id: from.into(),
        to_clinic_id: to.into(),
        lines: vec![Line { medicine_id: pcm.clone(), quantity }],
        notes: None,
    };

    // The branch asks for 30.
    let mut tx = db.begin().await.unwrap();
    assert!(transfers::create(&mut tx, &ask(&main, &main, 5), pharmacist(&main)).await.is_err());
    assert!(transfers::create(&mut tx, &ask(&main, &branch, 0), pharmacist(&branch)).await.is_err());
    assert!(transfers::create(&mut tx, &ask(&main, &branch, 5), pharmacist(&third)).await.is_err(), "not their clinic");
    let id = transfers::create(&mut tx, &ask(&main, &branch, 30), pharmacist(&branch)).await.unwrap();
    // The branch cannot approve what Main sends, even its manager; nor can Main's pharmacist, nor is it sent unapproved.
    assert!(transfers::approve(&mut tx, &id, manager(&branch)).await.is_err());
    assert!(transfers::approve(&mut tx, &id, pharmacist(&main)).await.is_err());
    assert!(transfers::send(&mut tx, &id, &BTreeMap::new(), manager(&main)).await.is_err());
    transfers::approve(&mut tx, &id, manager(&main)).await.unwrap();
    tx.commit().await.unwrap();
    assert!(transfers::detail(&db, &id, manager(&third)).await.is_err(), "another clinic's transfer");
    assert_eq!(transfers::list(&db, manager(&third)).await.unwrap().rows.len(), 0);
    let l = transfers::list(&db, pharmacist(&main)).await.unwrap();
    assert_eq!((l.clinics.len(), l.to_do, l.rows[0].can.send), (3, 1, true));
    assert_eq!(transfers::list(&db, pharmacist(&branch)).await.unwrap().to_do, 0);

    // Too many is refused and moves nothing.
    let d = transfers::detail(&db, &id, pharmacist(&main)).await.unwrap();
    assert_eq!((d.items[0].quantity, d.items[0].on_shelf), (30, 70));
    let mut tx = db.begin().await.unwrap();
    assert!(transfers::send(&mut tx, &id, &BTreeMap::from([(d.items[0].id.clone(), 31)]), pharmacist(&main)).await.is_err());
    drop(tx);
    // Sent: 20 of the batch that expires first, 10 of the other.
    let mut tx = db.begin().await.unwrap();
    transfers::send(&mut tx, &id, &BTreeMap::new(), pharmacist(&main)).await.unwrap();
    assert!(transfers::send(&mut tx, &id, &BTreeMap::new(), pharmacist(&main)).await.is_err(), "sent once");
    assert!(transfers::cancel(&mut tx, &id, "changed our mind", pharmacist(&main)).await.is_err(), "already sent");
    tx.commit().await.unwrap();
    let d = transfers::detail(&db, &id, pharmacist(&branch)).await.unwrap();
    let sent: Vec<(&str, i64)> = d.batches.iter().map(|b| (b.batch_no.as_str(), b.sent)).collect();
    assert_eq!(sent, [("SOON", 20), ("LATE", 10)]);
    assert_eq!((shelf(&db, &main, &pcm).await, shelf(&db, &branch, &pcm).await), (40, 0));
    // On the way counts as coming, so it is not ordered twice.
    let level = async |n: i64| {
        sqlx::query(&db.sql("UPDATE medicines SET reorder_level = ?")).bind(n).execute(db.pool()).await.unwrap();
        purchasing::suggestions(&db).await.unwrap().into_iter().map(|s| (s.on_shelf, s.on_order)).collect::<Vec<_>>()
    };
    assert_eq!(level(80).await, [(40, 30)]);
    assert_eq!(level(50).await, [], "40 on the shelf alone would be low");

    // 4 of the later batch did not come: a reason is needed, and they are on nobody's shelf.
    let late = d.batches[1].id.clone();
    let got = |n: i64, why: Option<&str>| Receive { received: BTreeMap::from([(late.clone(), n)]), short_reason: why.map(String::from) };
    for (r, w) in [(got(6, None), pharmacist(&branch)), (got(11, None), pharmacist(&branch)), (got(10, None), pharmacist(&main))] {
        let mut tx = db.begin().await.unwrap();
        assert!(transfers::receive(&mut tx, &id, &r, w).await.is_err());
    }
    assert_eq!(shelf(&db, &branch, &pcm).await, 0);
    let mut tx = db.begin().await.unwrap();
    transfers::receive(&mut tx, &id, &got(6, Some("Crushed in the box")), pharmacist(&branch)).await.unwrap();
    assert!(transfers::receive(&mut tx, &id, &got(6, Some("again")), pharmacist(&branch)).await.is_err(), "received once");
    tx.commit().await.unwrap();
    assert_eq!((shelf(&db, &main, &pcm).await, shelf(&db, &branch, &pcm).await), (40, 26));
    let d = transfers::detail(&db, &id, pharmacist(&main)).await.unwrap();
    assert_eq!((d.row.transfer.status.as_str(), d.row.transfer.short, d.row.transfer.short_reason.as_deref()), ("received", 4, Some("Crushed in the box")));
    // Every shelf equals the sum of its movements.
    let off: i64 = sqlx::query_scalar(
        "SELECT CAST(COUNT(*) AS BIGINT) FROM stock s WHERE s.qty_available <> (SELECT COALESCE(SUM(m.quantity), 0) FROM stock_movements m \
         WHERE m.location_id = s.location_id AND m.batch_id = s.batch_id AND m.bucket = 'available')",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(off, 0);

    // Main's manager sends some without being asked: no approval step. More than the shelf holds is refused; then cancelled.
    let mut tx = db.begin().await.unwrap();
    let id = transfers::create(&mut tx, &ask(&main, &third, 60), manager(&main)).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let e = transfers::send(&mut tx, &id, &BTreeMap::new(), pharmacist(&main)).await.unwrap_err();
    assert!(e.to_string().contains("only 40"), "{e}");
    drop(tx);
    let mut tx = db.begin().await.unwrap();
    assert!(transfers::cancel(&mut tx, &id, " ", pharmacist(&third)).await.is_err());
    transfers::cancel(&mut tx, &id, "Not needed", pharmacist(&third)).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!((shelf(&db, &main, &pcm).await, shelf(&db, &third, &pcm).await), (40, 0));
    // The counter sees only its own clinic's shelf.
    for (clinic, has) in [(&main, 40), (&branch, 26), (&third, 0)] {
        assert_eq!(clinicflow_store::repo::pharmacy::search(&db, clinic, "para", 5).await.unwrap()[0].in_stock, has);
    }

    // Told: Main's manager (asked, then short), the branch's pharmacist (on the way), nobody at the third clinic.
    let mut told = vec![];
    for u in &staff {
        let mut t: Vec<String> = notifications::for_user(&db, u, 20).await.unwrap().into_iter().map(|n| n.title).collect();
        t.sort();
        told.push(t.join(", "));
    }
    assert_eq!(
        told,
        ["Paracetamol 650 mg is running low, Stock came short, Stock transfer to approve", "Paracetamol 650 mg is running low", "Stock is on the way", ""]
    );

    // A central store: Main (40) buys for Branch (26) and Third (0). Nobody else sees its page.
    sqlx::query("UPDATE medicines SET reorder_level = 50").execute(db.pool()).await.unwrap();
    let everyone = Who { user_id: &owner, clinic: None, approver: true };
    assert!(central::overview(&db, everyone).await.unwrap().central.is_none());
    let mut tx = db.begin().await.unwrap();
    assert!(central::supply(&mut tx, &[], everyone).await.is_err(), "not chosen yet");
    assert!(central::choose(&mut tx, Some("nowhere")).await.is_err());
    central::choose(&mut tx, Some(&main)).await.unwrap();
    // Branch keeps less than the others; Third fills up to 95.
    assert!(central::set_level(&mut tx, &branch, &pcm, 20, Some(20)).await.is_err());
    central::set_level(&mut tx, &branch, &pcm, 20, None).await.unwrap();
    central::set_level(&mut tx, &third, &pcm, 30, None).await.unwrap();
    central::set_level(&mut tx, &third, &pcm, 30, Some(95)).await.unwrap();
    tx.commit().await.unwrap();
    let r = stock::shelf(&db, &third, "", "all").await.unwrap().rows.remove(0);
    assert_eq!((r.reorder_level, r.refill_to), (30, Some(95)));
    assert_eq!(stock::shelf(&db, &branch, "", "low").await.unwrap().low, 0, "26 is above its own level of 20");
    assert!(!central::overview(&db, manager(&branch)).await.unwrap().mine);
    let o = central::overview(&db, manager(&main)).await.unwrap();
    assert_eq!(o.branches.iter().map(|b| (b.clinic.name.as_str(), b.lines[0].ask, b.lines[0].central_has)).collect::<Vec<_>>(), [("Third", 100, 40)]);
    assert_eq!((o.buy[0].packs, o.buy[0].cost_per_pack), (6, Some(2_000)), "40 on the shelf, filled up to 100");
    assert_eq!((o.month.transfers, o.month.came_pct), (1, 86), "26 of 30 came");

    // Its transfer is made, then not asked again; what was promised must be bought too.
    let give = [central::Give { clinic_id: third.clone(), medicine_id: pcm.clone(), quantity: 100 }];
    let mut tx = db.begin().await.unwrap();
    assert!(central::supply(&mut tx, &give, manager(&branch)).await.is_err(), "not the central store");
    let made = central::supply(&mut tx, &give, manager(&main)).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(transfers::detail(&db, &made[0], manager(&third)).await.unwrap().row.transfer.status, "approved");
    let o = central::overview(&db, manager(&main)).await.unwrap();
    assert!(o.branches.is_empty());
    assert_eq!((o.buy[0].promised, o.buy[0].packs), (100, 16), "60 short, and its own 100");

    // One draft order for the supplier; then there is nothing left to buy.
    let l = central::BuyLine { medicine_id: pcm.clone(), supplier_id: o.buy[0].supplier_id.clone().unwrap(), packs: 16, cost_per_pack: 2_000 };
    let mut tx = db.begin().await.unwrap();
    let made = central::order(&mut tx, &[l], manager(&main)).await.unwrap();
    tx.commit().await.unwrap();
    let d = purchasing::order(&db, &made[0]).await.unwrap();
    assert_eq!((d.order.status.as_str(), d.items[0].packs), ("draft", 16));
    assert!(central::overview(&db, manager(&main)).await.unwrap().buy.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
