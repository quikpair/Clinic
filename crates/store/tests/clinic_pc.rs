//! A clinic PC by itself: its backup and bringing it back, its licence, and its work on the Activity page online.
//! On Postgres when CF_TEST_POSTGRES is set, else SQLite.

use clinicflow_store::platform::Place;
use clinicflow_store::repo::{activity, auth, demo};
use clinicflow_store::sync::{self, Applied, Link, Node, PullBody, PullReply, PushBody};
use clinicflow_store::{Db, Places, Result, Sealer, StoreError, Tenant, Tenants, backup, licence, now_ms, testing};
use std::path::{Path, PathBuf};

const DAY: i64 = 86_400_000;

async fn computer(name: &str) -> (Tenants, PathBuf) {
    let dir = std::env::temp_dir().join(format!("cf-pc-{name}-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let control = Db::connect(&testing::database_url(&dir, "control").await.unwrap(), &format!("device-{name}")).await.unwrap();
    control.migrate_control().await.unwrap();
    // As in the desktop app: each clinic gets its own database on the PC's PostgreSQL.
    let places = Places { shared: None, server: testing::postgres_server() };
    (Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap()).with_places(places), dir)
}

async fn clinic(t: &Tenants, dir: &Path, slug: &str) -> (Tenant, Db) {
    let c = t.create(slug, "Demo", &testing::database_url(dir, "t").await.unwrap(), "reception,billing", 1).await.unwrap();
    let db = t.db(&c).await.unwrap();
    demo::seed(&db).await.unwrap();
    (c, db)
}

async fn count(db: &Db, what: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM {what}")).fetch_one(db.pool()).await.unwrap()
}

fn told<T: std::fmt::Debug>(r: Result<T>) -> String {
    r.unwrap_err().to_string()
}

#[tokio::test]
async fn a_backup_comes_back_on_another_pc() {
    let (old, dir) = computer("old").await;
    // Its own account name: the database on the test server is called after it.
    let id = clinicflow_domain::new_id();
    let slug = format!("pc{}", &id[id.len() - 12..]);
    let (c, db) = clinic(&old, &dir, &slug).await;
    let (files, disk) = (dir.join("files"), dir.join("usb"));
    std::fs::create_dir_all(files.join(&slug).join("scans")).unwrap();
    std::fs::create_dir_all(&disk).unwrap();
    let picture: Vec<u8> = (0..1_700_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(files.join(&slug).join("scans/xray"), &picture).unwrap();
    std::fs::write(files.join(&slug).join("empty"), b"").unwrap();
    // A secret locked with this computer's own key.
    let secret = old.sealer().seal("app secret").unwrap();
    let user: String = sqlx::query_scalar("SELECT id FROM users WHERE email = 'owner@demo'").fetch_one(db.pool()).await.unwrap();
    let q = db.sql("INSERT INTO two_step (user_id, secret_sealed, confirmed_at, last_step, recovery) VALUES (?, ?, NULL, 0, '[]')");
    sqlx::query(&q).bind(&user).bind(&secret).execute(db.pool()).await.unwrap();
    auth::login(&db, "nurse@demo", demo::PASSWORD, "d").await.unwrap();

    // Chosen in Settings: a folder that is there and a password, which is never kept readable.
    let plan = |folder: &Path, password: &str| backup::PlanInput { folder: folder.to_string_lossy().into(), daily: true, password: password.into() };
    let save = async |p| backup::save_plan(&db, old.sealer(), &p).await;
    assert!(save(plan(&dir.join("nowhere"), "long enough")).await.is_err());
    assert!(save(plan(&disk, "short")).await.is_err() && save(plan(&disk, "")).await.is_err());
    assert!(!backup::due(&db).await.unwrap());
    let p = save(plan(&disk, "correct horse")).await.unwrap();
    assert!(p.has_password && p.daily && backup::due(&db).await.unwrap());
    assert!(save(plan(&disk, "")).await.is_ok(), "empty keeps the password");
    assert_ne!(sync::state(&db, "backup.password").await.unwrap().unwrap(), "correct horse");

    let p = backup::run(&old, &c, &files, true).await.unwrap();
    assert!(p.error.is_none() && p.last_at.is_some() && !backup::due(&db).await.unwrap());
    let file = disk.join(p.last_file.unwrap());
    let bytes = std::fs::read(&file).unwrap();
    assert!(bytes.len() > 1_700_000 && std::fs::read_dir(&disk).unwrap().count() == 1, "no half-made file left");
    assert!(!bytes.windows(10).any(|w| w == b"owner@demo"), "nothing readable in it");

    // Another computer. A wrong password, another file, one cut short or changed: nothing is made.
    let (new, there) = computer("new").await;
    let new_files = there.join("files");
    let back = async |f: &Path, password: &str| backup::restore(&new, &new_files, f, password, &Place::OurServer).await;
    assert_eq!(told(back(&file, "wrong horse").await), "Wrong backup password");
    let other = there.join("photo.jpg");
    std::fs::write(&other, b"not ours at all, only a photo").unwrap();
    assert!(told(back(&other, "correct horse").await).contains("not a ClinicFlow backup"));
    if testing::postgres_server().is_none() {
        // A clinic PC keeps its data in PostgreSQL, so that is where a backup is brought back.
        return;
    }
    let cut = there.join("cut");
    std::fs::write(&cut, &bytes[..bytes.len() - 900_000]).unwrap();
    assert!(told(back(&cut, "correct horse").await).contains("damaged"));
    let mut turned = bytes.clone();
    let mid = turned.len() / 2;
    turned[mid] ^= 1;
    std::fs::write(&cut, &turned).unwrap();
    assert!(told(back(&cut, "correct horse").await).contains("damaged"));
    assert!(new.list().await.unwrap().is_empty() && !new_files.join(&slug).exists());

    // Nothing of those tries is in the way of the real thing.
    let t = back(&file, "correct horse").await.unwrap();
    assert_eq!((t.slug.as_str(), t.name.as_str(), t.modules.as_str(), t.status.as_str()), (slug.as_str(), "Demo", "reception,billing", "active"));
    let b = new.db(&t).await.unwrap();
    for table in ["patients", "users", "invoices", "change_log", "encounters", "medicines", "number_sequences"] {
        assert_eq!(count(&b, table).await, count(&db, table).await, "{table}");
    }
    assert_eq!(count(&b, "sessions").await, 0, "everybody signs in again");
    auth::login(&b, "nurse@demo", demo::PASSWORD, "d").await.unwrap();
    let kept: String = sqlx::query_scalar("SELECT secret_sealed FROM two_step").fetch_one(b.pool()).await.unwrap();
    assert_eq!(new.sealer().open(&kept).unwrap(), "app secret", "locked with the new computer's key");
    assert_eq!(std::fs::read(new_files.join(&slug).join("scans/xray")).unwrap(), picture);
    assert_eq!(std::fs::read(new_files.join(&slug).join("empty")).unwrap().len(), 0);
    assert!(back(&file, "correct horse").await.is_err(), "it is there already");
    assert_eq!(std::fs::read(new_files.join(&slug).join("scans/xray")).unwrap(), picture, "and stays as it was");

    // The power went while it was being brought back: at the next start it is cleared, and can be done again. A
    // finished clinic is never touched, nor one that something still uses.
    assert_eq!(new.clear_unfinished(&new_files).await.unwrap(), 0);
    let half = new.control().sql("UPDATE tenants SET status = 'setting_up' WHERE slug = ?");
    sqlx::query(&half).bind(&slug).execute(new.control().pool()).await.unwrap();
    let url = clinicflow_store::tenants::postgres_database_url(&testing::postgres_server().unwrap(), &format!("clinicflow_t_{slug}"));
    let user = Db::connect(&url, "user").await.unwrap();
    assert!(new.clear_unfinished(&new_files).await.is_err() && new_files.join(&slug).exists());
    user.close().await;
    assert_eq!(new.clear_unfinished(&new_files).await.unwrap(), 1);
    assert!(new.list().await.unwrap().is_empty() && !new_files.join(&slug).exists());
    back(&file, "correct horse").await.unwrap();
}

struct Direct {
    cloud: Db,
    node: Node,
}

impl Link for Direct {
    async fn push(&self, b: &PushBody) -> Result<Applied> {
        sync::serve_push(&self.cloud, &self.node, b).await
    }
    async fn pull(&self, b: &PullBody) -> Result<PullReply> {
        sync::serve_pull(&self.cloud, &self.node, b).await
    }
    async fn mrn_block(&self) -> Result<(i64, i64)> {
        sync::reserve_mrn_block(&self.cloud, sync::MRN_BLOCK).await
    }
}

#[tokio::test]
async fn work_on_the_pc_shows_online_and_the_licence_counts_down() {
    let (online, dir) = computer("online").await;
    let (c, cloud) = clinic(&online, &dir, "demo").await;
    let pc = Db::connect(&testing::database_url(&dir, "pc").await.unwrap(), "pc-device-1").await.unwrap();
    pc.migrate_tenant().await.unwrap();
    let (node, _) = sync::register_node(&cloud, "Front desk", "pc-device-1", None, true).await.unwrap();
    sync::become_node(&pc, "https://cloud.example", &node.code, "sealed").await.unwrap();
    let link = Direct { cloud: cloud.clone(), node };
    sync::round(&pc, &link).await.unwrap();

    // A nurse changes a price on the PC; pay is written there too, which is never told.
    let nurse: String = sqlx::query_scalar("SELECT id FROM users WHERE email = 'nurse@demo'").fetch_one(pc.pool()).await.unwrap();
    let before = count(&cloud, "change_log").await;
    let mut tx = pc.acting(&nurse).begin().await.unwrap();
    tx.log("suppliers", "s1", "insert", &serde_json::json!({"city": "Manjeri"})).await.unwrap();
    tx.log("staff_pay", "p1", "insert", &serde_json::json!({"amount": 1_800_000})).await.unwrap();
    tx.commit().await.unwrap();
    for _ in 0..2 {
        sync::round(&pc, &link).await.unwrap();
    }
    let f = activity::Filter { user_id: nurse.clone(), ..Default::default() };
    let seen = activity::list(&cloud, &f).await.unwrap();
    assert_eq!(seen.iter().filter(|e| e.what == "added supplier").count(), 1, "once: {seen:?}");
    assert_eq!(count(&cloud, "change_log WHERE table_name = 'staff_pay'").await, 0);
    let own = count(&pc, "change_log WHERE device_id = 'pc-device-1' AND table_name <> 'staff_pay'").await;
    assert_eq!(count(&cloud, "change_log").await, before + own);
    // A PC speaks only for itself.
    let line =
        sync::LogLine { id: "x1".into(), hlc: 5, table_name: "suppliers".into(), row_id: "s".into(), op: "insert".into(), data: "{}".into(), user_id: None };
    link.push(&PushBody { schema: sync::schema_version(), log: vec![line], ..Default::default() }).await.unwrap();
    assert_eq!(count(&cloud, "change_log WHERE id = 'x1' AND device_id = 'pc-device-1'").await, 1);

    // The licence: 30 days from the last round, told in the last ten.
    let now = now_ms();
    assert_eq!(licence::until(&cloud, "demo").await.unwrap(), None, "no limit online");
    let sign = async |at: i64| licence::sign(&online, &c, "pc-device-1", at).await.unwrap();
    licence::keep(&pc, "demo", &sign(now - 25 * DAY).await).await.unwrap();
    assert_eq!(licence::until(&pc, "demo").await.unwrap(), Some(now + 5 * DAY));
    assert!(!licence::ended(&pc, "demo").await.unwrap());
    assert!(licence::notice(&pc, "demo").await.unwrap().unwrap().contains("within 5 days"));
    licence::keep(&pc, "demo", &sign(now - 31 * DAY).await).await.unwrap();
    assert!(licence::ended(&pc, "demo").await.unwrap());
    // Made longer by hand: it no longer reads, and the last good round counts.
    let kept = sync::state(&pc, "licence").await.unwrap().unwrap();
    sync::set_state(&pc, "licence", &kept.replace("reception", "pharmacy")).await.unwrap();
    sync::set_state(&pc, "last.ok_at", &(now - 40 * DAY).to_string()).await.unwrap();
    assert!(licence::ended(&pc, "demo").await.unwrap());
    // Not for this company, not for this computer, not signed by the same ClinicFlow: refused.
    let (stranger, _) = computer("stranger").await;
    for (company, s) in [
        ("other", sign(now).await),
        ("demo", licence::sign(&online, &c, "pc-device-2", now).await.unwrap()),
        ("demo", licence::sign(&stranger, &c, "pc-device-1", now).await.unwrap()),
    ] {
        assert!(matches!(licence::keep(&pc, company, &s).await, Err(StoreError::Conflict(_))));
    }
    // One round and it works again.
    licence::keep(&pc, "demo", &sign(now).await).await.unwrap();
    assert!(!licence::ended(&pc, "demo").await.unwrap() && licence::notice(&pc, "demo").await.unwrap().is_none());
}
