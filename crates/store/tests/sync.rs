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
    let (node, token) = sync::register_node(&cloud, "Front desk", "pc-device-1", None, false).await.unwrap();
    assert_eq!(node.code, "S1");
    assert_eq!(sync::node_by_token(&cloud, &token).await.unwrap().id, node.id);
    let (again, _) = sync::register_node(&cloud, "Front desk", "pc-device-1", None, false).await.unwrap();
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
    let ready = billing::ready_to_bill(&cloud, None).await.unwrap();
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
    let (node, _) = sync::register_node(&cloud, "Front desk", "pc-device-1", None, false).await.unwrap();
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

async fn pair(dir: &std::path::Path) -> (Db, Db, Direct) {
    std::fs::create_dir_all(dir).unwrap();
    let cloud = db(dir, "cloud", "cloud-server").await;
    assert!(demo::seed(&cloud).await.unwrap());
    let pc = db(dir, "pc", "pc-device-1").await;
    let (node, _) = sync::register_node(&cloud, "Front desk", "pc-device-1", None, true).await.unwrap();
    sync::become_node(&pc, "https://cloud.example", &node.code, "sealed").await.unwrap();
    let link = Direct { cloud: cloud.clone(), node, online: true };
    sync::round(&pc, &link).await.unwrap();
    (cloud, pc, link)
}

async fn walk_in(db: &Db, name: &str, doctor: &str) -> encounters::EncounterRow {
    let p = new_patient(db, name).await;
    let mut tx = db.begin().await.unwrap();
    let c = serde_json::from_value(serde_json::json!({"patient_id": p.id, "practitioner_id": doctor})).unwrap();
    let v = encounters::check_in(&mut tx, &c, None).await.unwrap();
    tx.commit().await.unwrap();
    v
}

/// The internet is down and patients check in at the desk and online for the same doctor: one queue, nobody lost,
/// both sides show the same tokens in the end, and check-in goes on.
#[tokio::test]
async fn one_queue_when_apart() {
    let dir = std::env::temp_dir().join(format!("cf-sync-queue-{}", clinicflow_domain::new_id()));
    let (cloud, pc, link) = pair(&dir).await;
    // A doctor without a queue yet today.
    let doctor: String = sqlx::query_scalar("SELECT p.id FROM practitioners p JOIN practitioner_clinics c ON c.practitioner_id = p.id WHERE NOT EXISTS (SELECT 1 FROM queues q WHERE q.practitioner_id = p.id) LIMIT 1")
        .fetch_optional(cloud.pool())
        .await
        .unwrap()
        .unwrap_or_default();
    let doctor = if doctor.is_empty() {
        for db in [&cloud, &pc] {
            for t in ["queue_tokens", "queues", "number_sequences WHERE key = 'token'"] {
                sqlx::query(&format!("DELETE FROM {t}")).execute(db.pool()).await.unwrap();
            }
        }
        encounters::practitioners(&cloud, None).await.unwrap()[0].id.clone()
    } else {
        doctor
    };
    for (db, name) in [(&pc, "Desk One"), (&pc, "Desk Two"), (&cloud, "Online One"), (&cloud, "Online Two"), (&cloud, "Online Three")] {
        assert!(walk_in(db, name, &doctor).await.token.is_some());
    }
    for _ in 0..3 {
        sync::round(&pc, &link).await.unwrap();
    }
    let q = "SELECT t.token_no || ' ' || p.full_name || ' ' || CAST(t.sequence AS TEXT) FROM queue_tokens t JOIN patients p ON p.id = t.patient_id JOIN queues q ON q.id = t.queue_id WHERE q.practitioner_id = ? ORDER BY t.sequence";
    let list = async |db: &Db| sqlx::query_scalar::<_, String>(&db.sql(q)).bind(&doctor).fetch_all(db.pool()).await.unwrap();
    let (here, there) = (list(&pc).await, list(&cloud).await);
    assert_eq!(here, there);
    assert_eq!(here.len(), 5, "{here:?}");
    assert!(here[3].contains("B Desk One") && here[4].contains("B Desk Two"), "{here:?}");
    assert_eq!((sync::open_issues(&pc).await.unwrap().len(), sync::open_issues(&cloud).await.unwrap().len()), (0, 0));
    assert!(walk_in(&pc, "Next Here", &doctor).await.token.is_some());
    sync::round(&pc, &link).await.unwrap();
    assert!(walk_in(&cloud, "Next There", &doctor).await.token.is_some());
    sync::round(&pc, &link).await.unwrap();
    assert_eq!((list(&pc).await.len(), list(&cloud).await), (7, list(&pc).await));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A PC that lost its data gets everything back, also what it once made itself, and never gives an old number again.
#[tokio::test]
async fn a_pc_starts_over() {
    let dir = std::env::temp_dir().join(format!("cf-sync-over-{}", clinicflow_domain::new_id()));
    let (cloud, pc, link) = pair(&dir).await;
    let mine = new_patient(&pc, "Made Here").await;
    sync::round(&pc, &link).await.unwrap();
    let again = db(&dir, "pc2", "pc-device-1").await;
    let (node, _) = sync::register_node(&cloud, "Front desk", "pc-device-1", None, true).await.unwrap();
    assert_eq!(node.code, "S2");
    sync::become_node(&again, "https://cloud.example", &node.code, "sealed").await.unwrap();
    let link = Direct { cloud: cloud.clone(), node, online: true };
    sync::round(&again, &link).await.unwrap();
    assert_eq!(name_of(&again, &mine.id).await, "Made Here");
    assert_eq!(count(&again, "patients").await, count(&cloud, "patients").await);
    counts_add_up(&again).await;
    assert_eq!(sync::round(&again, &link).await.unwrap().received.applied, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A clash is written down once, however often the row comes, and settles itself when the row fits.
#[tokio::test]
async fn a_clash_is_told_once() {
    let dir = std::env::temp_dir().join(format!("cf-sync-clash-{}", clinicflow_domain::new_id()));
    let (cloud, pc, link) = pair(&dir).await;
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
    for _ in 0..3 {
        sync::round(&pc, &link).await.unwrap();
    }
    assert_eq!((count(&pc, "sync_issues").await, count(&cloud, "sync_issues").await), (1, 1));
    // Marked as looked at: the same row does not come back as new.
    let id = sync::open_issues(&cloud).await.unwrap()[0].id.clone();
    sync::resolve_issue(&cloud, &id).await.unwrap();
    sync::round(&pc, &link).await.unwrap();
    assert_eq!(count(&cloud, "sync_issues").await, 1);
    // Someone gives the one made here another code: both rows are everywhere, nothing left open.
    let mut tx = pc.begin().await.unwrap();
    let q = tx.sql("UPDATE services SET code = 'HOLTER2', updated_at = ?, updated_by_device = ? WHERE id = 'svc-pc'");
    let (hlc, dev) = (tx.hlc(), tx.device());
    sqlx::query(&q).bind(hlc).bind(dev).execute(&mut *tx.tx).await.unwrap();
    tx.commit().await.unwrap();
    sync::round(&pc, &link).await.unwrap();
    for db in [&pc, &cloud] {
        assert_eq!(count(db, "services WHERE name = 'Holter'").await, 2);
        assert!(sync::open_issues(db).await.unwrap().is_empty());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The PC's clock was a year ahead: the cloud refuses its rows with a clear message, and once the clock is right
/// they are stamped again and go through; a later change online then wins.
#[tokio::test]
async fn a_wrong_clock() {
    let dir = std::env::temp_dir().join(format!("cf-sync-clock-{}", clinicflow_domain::new_id()));
    let (cloud, pc, link) = pair(&dir).await;
    let p = new_patient(&pc, "Before").await;
    let ahead = (clinicflow_store::now_ms() + 365 * 86_400_000) << 16;
    let q = pc.sql("UPDATE patients SET full_name = 'From The Future', updated_at = ? WHERE id = ?");
    sqlx::query(&q).bind(ahead).bind(&p.id).execute(pc.pool()).await.unwrap();
    let e = sync::round(&pc, &link).await.unwrap_err();
    assert!(e.to_string().contains("date or time"), "{e}");
    // The clock is right again; the PC has seen its own stamp from the future.
    pc.observe(ahead);
    sync::round(&pc, &link).await.unwrap();
    assert_eq!(name_of(&cloud, &p.id).await, "From The Future");
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    rename(&cloud, &p.id, "Corrected Online").await;
    sync::round(&pc, &link).await.unwrap();
    assert_eq!(name_of(&pc, &p.id).await, "Corrected Online");
    let _ = std::fs::remove_dir_all(&dir);
}

/// More rows changed by one statement than fit in a page: all of them go.
#[tokio::test]
async fn many_rows_with_one_stamp() {
    let dir = std::env::temp_dir().join(format!("cf-sync-page-{}", clinicflow_domain::new_id()));
    let (cloud, pc, link) = pair(&dir).await;
    let mut tx = cloud.begin().await.unwrap();
    let (hlc, dev) = (tx.hlc(), tx.device());
    for i in 0..700 {
        let q = tx.sql(
            "INSERT INTO services (id, code, name, category, module, default_price, tax_rate, is_practitioner_fee, is_active, version, updated_at, updated_by_device) \
             VALUES (?, ?, 'Bulk', 'procedure', 'reception', 25000, 0, 0, 1, 1, ?, ?)",
        );
        sqlx::query(&q).bind(format!("bulk-{i}")).bind(format!("BULK{i}")).bind(hlc).bind(&dev).execute(&mut *tx.tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    sync::round(&pc, &link).await.unwrap();
    assert_eq!(count(&pc, "services WHERE name = 'Bulk'").await, 700);
    let _ = std::fs::remove_dir_all(&dir);
}
