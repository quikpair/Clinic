//! A clinic PC and the cloud, as two databases: first copy, work on both sides, newest change wins, reserved MRNs,
//! PC codes in numbers, clashes kept for a person. On Postgres when CF_TEST_POSTGRES is set, else SQLite.

use clinicflow_store::repo::{billing, cash, demo, encounters, patients, stock};
use clinicflow_store::sync::{self, Applied, Link, Node, PullBody, PullReply, PushBody};
use clinicflow_store::{Db, Result};

struct Direct {
    cloud: Db,
    node: Node,
    online: bool,
}

impl Link for Direct {
    async fn push(&self, b: &PushBody) -> Result<Applied> {
        if !self.online {
            return Err(clinicflow_store::StoreError::Remote("offline".into()));
        }
        sync::serve_push(&self.cloud, &self.node, b).await
    }
    async fn pull(&self, b: &PullBody) -> Result<PullReply> {
        sync::serve_pull(&self.cloud, &self.node, b).await
    }
    async fn mrn_block(&self) -> Result<(i64, i64)> {
        sync::reserve_mrn_block(&self.cloud, sync::MRN_BLOCK).await
    }
}

async fn db(dir: &std::path::Path, name: &str, device: &str) -> Db {
    let url = clinicflow_store::testing::database_url(dir, name).await.unwrap();
    let db = Db::connect(&url, device).await.unwrap();
    db.migrate_tenant().await.unwrap();
    db
}

async fn count(db: &Db, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}")).fetch_one(db.pool()).await.unwrap()
}

async fn name_of(db: &Db, id: &str) -> String {
    sqlx::query_scalar(&db.sql("SELECT full_name FROM patients WHERE id = ?")).bind(id).fetch_one(db.pool()).await.unwrap()
}

async fn rename(db: &Db, id: &str, name: &str) {
    let mut tx = db.begin().await.unwrap();
    let q = tx.sql("UPDATE patients SET full_name = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ?");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q).bind(name).bind(hlc).bind(dev).bind(id).execute(&mut *tx.tx).await.unwrap();
    tx.commit().await.unwrap();
}

async fn new_patient(db: &Db, name: &str) -> patients::Patient {
    let mut tx = db.begin().await.unwrap();
    let p = patients::create(&mut tx, &patients::NewPatient { name: name.into(), ..Default::default() }, None, None).await.unwrap();
    tx.commit().await.unwrap();
    p
}

#[tokio::test]
async fn clinic_pc_and_cloud_stay_in_step() {
    let dir = std::env::temp_dir().join(format!("cf-sync-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cloud = db(&dir, "cloud", "cloud-server").await;
    assert!(demo::seed(&cloud).await.unwrap());
    let pc = db(&dir, "pc", "pc-device-1").await;

    // Connect the PC: code S1, no MRNs of its own yet.
    let (node, token) = sync::register_node(&cloud, "Front desk", "pc-device-1", None).await.unwrap();
    assert_eq!(node.code, "S1");
    assert_eq!(sync::node_by_token(&cloud, &token).await.unwrap().id, node.id);
    let (again, _) = sync::register_node(&cloud, "Front desk", "pc-device-1", None).await.unwrap();
    assert_eq!(again.code, "S1", "the same PC connecting again keeps its code");
    assert!(sync::node_by_token(&cloud, &token).await.is_err(), "the old token stops working");
    sync::become_node(&pc, "https://cloud.example", "S1", "sealed").await.unwrap();
    let mut link = Direct { cloud: cloud.clone(), node: again, online: true };

    // First round copies the company to the PC and reserves 200 MRNs.
    let r = sync::round(&pc, &link).await.unwrap();
    assert!(r.received.applied > 20, "{r:?}");
    for t in ["patients", "practitioners", "services", "users", "clinics", "medicines", "stock"] {
        assert_eq!(count(&pc, t).await, count(&cloud, t).await, "{t}");
    }
    assert_eq!(r.mrn_left, 200);
    let again = sync::round(&pc, &link).await.unwrap();
    assert_eq!((again.sent, again.received.applied), (0, 0), "nothing new, nothing moves");

    // Work on the PC: a patient from the reserved block, a visit numbered with the PC code.
    let walk_in = new_patient(&pc, "Pc Walk In").await;
    let cloud_patients = count(&cloud, "patients").await;
    assert!(!walk_in.mrn.contains("S1"), "a reserved MRN looks like today's: {}", walk_in.mrn);
    let doc = encounters::practitioners(&pc, None).await.unwrap().into_iter().next().unwrap();
    let mut tx = pc.begin().await.unwrap();
    let c = encounters::CheckIn {
        patient_id: walk_in.id.clone(),
        practitioner_id: doc.id.clone(),
        clinic_id: None,
        reason: String::new(),
        pay_first: true,
        charges: vec![],
        follow_up: false,
    };
    let visit = encounters::check_in(&mut tx, &c, None).await.unwrap();
    tx.commit().await.unwrap();
    assert!(visit.encounter_no.contains("/S1/"), "{}", visit.encounter_no);

    // Work in the cloud at the same time: its MRN comes after the PC's block.
    let online = new_patient(&cloud, "Booked Online").await;
    assert_ne!(online.mrn, walk_in.mrn);

    let r = sync::round(&pc, &link).await.unwrap();
    assert!(r.sent >= 3, "{r:?}");
    assert_eq!(count(&cloud, "patients").await, cloud_patients + 2);
    assert_eq!(name_of(&cloud, &walk_in.id).await, "Pc Walk In");
    assert_eq!(name_of(&pc, &online.id).await, "Booked Online");
    let ready = billing::ready_to_bill(&cloud).await.unwrap();
    assert!(ready.iter().any(|c| c.patient_id == walk_in.id && c.items.len() == 1), "the PC's visit and its bill line reach the cloud");

    // The same patient changed on both sides: the later change wins, everywhere.
    rename(&pc, &walk_in.id, "Name From PC").await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    rename(&cloud, &walk_in.id, "Name From Cloud").await;
    sync::round(&pc, &link).await.unwrap();
    assert_eq!(name_of(&pc, &walk_in.id).await, "Name From Cloud");
    assert_eq!(name_of(&cloud, &walk_in.id).await, "Name From Cloud");
    rename(&pc, &walk_in.id, "Fixed At Desk").await;
    sync::round(&pc, &link).await.unwrap();
    assert_eq!(name_of(&cloud, &walk_in.id).await, "Fixed At Desk");

    // The cash drawer reaches the cloud too: every table that is meant to sync does.
    let one = async |q: &str| sqlx::query_scalar::<_, String>(q).fetch_one(pc.pool()).await.unwrap();
    let (user, clinic) = (one("SELECT id FROM users ORDER BY id LIMIT 1").await, one("SELECT id FROM clinics ORDER BY id LIMIT 1").await);
    let mut tx = pc.begin().await.unwrap();
    cash::open(&mut tx, &user, &clinic, 50_000).await.unwrap();
    cash::spend(&mut tx, &user, &cash::ExpenseIn { category: "Tea".into(), amount: 4_000, note: None }).await.unwrap();
    tx.commit().await.unwrap();
    let (shifts, spent) = (count(&cloud, "cash_shifts").await, count(&cloud, "expenses").await);
    sync::round(&pc, &link).await.unwrap();
    assert_eq!((count(&cloud, "cash_shifts").await, count(&cloud, "expenses").await), (shifts + 1, spent + 1));

    // The same code made on both sides while apart: kept as a sync issue, nothing lost.
    for (db, id) in [(&pc, "svc-pc"), (&cloud, "svc-cloud")] {
        let mut tx = db.begin().await.unwrap();
        let q = tx.sql(
            "INSERT INTO services (id, code, name, category, module, default_price, tax_rate, is_practitioner_fee, is_active, version, updated_at, updated_by_device) \
             VALUES (?, 'HOLTER', 'Holter', 'procedure', 'reception', 25000, 0, 0, 1, 1, ?, ?)",
        );
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q).bind(id).bind(hlc).bind(dev).execute(&mut *tx.tx).await.unwrap();
        tx.commit().await.unwrap();
    }
    let r = sync::round(&pc, &link).await.unwrap();
    assert_eq!(r.received.issues, 1, "the cloud's Holter clashes on the PC");
    assert_eq!(sync::open_issues(&cloud).await.unwrap().len(), 1, "the PC's Holter clashes in the cloud");
    assert_eq!(sync::open_issues(&pc).await.unwrap()[0].table_name, "services");

    // WhatsApp jobs queued on the PC are sent by the cloud.
    let mut tx = pc.begin().await.unwrap();
    clinicflow_store::outbox::enqueue(
        &mut tx,
        "whatsapp.template",
        "receipt:PC-1",
        &serde_json::json!({"to": "919800000000", "event": "payment.received", "vars": ["A", "B", "C"]}),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let r = sync::round(&pc, &link).await.unwrap();
    assert_eq!(r.jobs, 1);
    let on_pc: String = sqlx::query_scalar("SELECT status FROM outbox WHERE dedupe_key = 'receipt:PC-1'").fetch_one(pc.pool()).await.unwrap();
    let online: String = sqlx::query_scalar("SELECT status FROM outbox WHERE dedupe_key = 'receipt:PC-1'").fetch_one(cloud.pool()).await.unwrap();
    assert_eq!((on_pc.as_str(), online.as_str()), ("done", "pending"));
    assert_eq!(sync::round(&pc, &link).await.unwrap().jobs, 0, "handed over once");

    // A PC may only send its own changes.
    let mut body = PushBody { schema: sync::schema_version(), ..Default::default() };
    let mut row = serde_json::Map::new();
    row.insert("updated_by_device".into(), "someone-else".into());
    body.tables.insert("patients".into(), vec![row]);
    assert!(sync::serve_push(&cloud, &link.node, &body).await.is_err());
    assert!(sync::serve_pull(&cloud, &link.node, &PullBody { schema: 1, ..Default::default() }).await.is_err(), "older app is told to update");

    // Offline for long: once the reserved MRNs run out, MRNs carry the PC code.
    sqlx::query("UPDATE number_sequences SET next_value = last_value + 1 WHERE key = 'mrn'").execute(pc.pool()).await.unwrap();
    sqlx::query("DELETE FROM sync_state WHERE key = 'mrn.spare'").execute(pc.pool()).await.unwrap();
    link.online = false;
    let late = new_patient(&pc, "Offline Late").await;
    assert!(late.mrn.contains("-S1-"), "{}", late.mrn);
    assert!(sync::round(&pc, &link).await.is_err());
    link.online = true;
    let r = sync::round(&pc, &link).await.unwrap();
    assert_eq!(r.mrn_left, 200, "back online: a new block");
    assert_eq!(name_of(&cloud, &late.id).await, "Offline Late");
    let _ = std::fs::remove_dir_all(&dir);
}

async fn shelf(db: &Db, batch: &str) -> i64 {
    sqlx::query_scalar(&db.sql("SELECT qty_available FROM stock WHERE batch_id = ?")).bind(batch).fetch_one(db.pool()).await.unwrap()
}

/// Every count equals the sum of its movements.
async fn counts_add_up(db: &Db) {
    let off: i64 = sqlx::query_scalar(
        "SELECT CAST(COUNT(*) AS BIGINT) FROM stock s WHERE s.qty_available <> (SELECT COALESCE(SUM(m.quantity), 0) FROM stock_movements m \
         WHERE m.location_id = s.location_id AND m.batch_id = s.batch_id AND m.bucket = 'available')",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(off, 0);
}

/// The internet is down and the same batch is sold at the counter and online: both sales come off, on both sides.
#[tokio::test]
async fn stock_sold_on_both_sides() {
    let dir = std::env::temp_dir().join(format!("cf-sync-stock-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cloud = db(&dir, "cloud", "cloud-server").await;
    assert!(demo::seed(&cloud).await.unwrap());
    let pc = db(&dir, "pc", "pc-device-1").await;
    let (node, _) = sync::register_node(&cloud, "Front desk", "pc-device-1", None).await.unwrap();
    sync::become_node(&pc, "https://cloud.example", "S1", "sealed").await.unwrap();
    let link = Direct { cloud: cloud.clone(), node, online: true };
    sync::round(&pc, &link).await.unwrap();
    counts_add_up(&pc).await;

    let clinic: String = sqlx::query_scalar("SELECT id FROM clinics").fetch_one(cloud.pool()).await.unwrap();
    let user: String = sqlx::query_scalar("SELECT id FROM users WHERE email = 'pharmacy@demo'").fetch_one(cloud.pool()).await.unwrap();
    let (batch, had): (String, i64) =
        sqlx::query_as("SELECT batch_id, qty_available FROM stock WHERE qty_available > 20 ORDER BY id LIMIT 1").fetch_one(cloud.pool()).await.unwrap();
    let change = async |db: &Db, qty: i64| {
        let mut tx = db.begin().await.unwrap();
        let a = stock::Adjust { batch_id: batch.clone(), action: "count".into(), qty, reason: "test".into() };
        stock::adjust(&mut tx, &clinic, &a, &user).await.unwrap();
        tx.commit().await.unwrap();
    };
    change(&pc, -3).await;
    change(&cloud, -5).await;
    change(&pc, -2).await;
    sync::round(&pc, &link).await.unwrap();
    sync::round(&pc, &link).await.unwrap();
    assert_eq!((shelf(&pc, &batch).await, shelf(&cloud, &batch).await), (had - 10, had - 10));

    // Each side takes all but 4: the count goes below zero, and both are told to count the shelf, once.
    change(&pc, -(had - 14)).await;
    change(&cloud, -(had - 14)).await;
    sync::round(&pc, &link).await.unwrap();
    sync::round(&pc, &link).await.unwrap();
    let below = 18 - had;
    assert_eq!((shelf(&pc, &batch).await, shelf(&cloud, &batch).await), (below, below));
    for db in [&pc, &cloud] {
        let open = sync::open_issues(db).await.unwrap();
        assert_eq!(open.len(), 1, "{open:?}");
        assert!(open[0].problem.contains("Count the shelf"), "{open:?}");
        counts_add_up(db).await;
    }
    // Part of it found, then the rest: adding works while below zero, and the issue closes on both sides.
    change(&cloud, 1).await;
    change(&cloud, 5 - below).await;
    sync::round(&pc, &link).await.unwrap();
    change(&pc, 1).await;
    sync::round(&pc, &link).await.unwrap();
    assert_eq!((shelf(&pc, &batch).await, shelf(&cloud, &batch).await), (7, 7));
    assert_eq!((sync::open_issues(&pc).await.unwrap().len(), sync::open_issues(&cloud).await.unwrap().len()), (0, 0));
    let _ = std::fs::remove_dir_all(&dir);
}
