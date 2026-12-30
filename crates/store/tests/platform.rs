//! Super admin (doc 18): logins, companies in the common database or their own, isolation, moving a company out.
//! The database parts need Postgres: they run when CF_TEST_POSTGRES is set (CI does), and are skipped otherwise.

use clinicflow_store::platform::{self, Place};
use clinicflow_store::repo::setup::Company;
use clinicflow_store::repo::{auth, patients};
use clinicflow_store::{Db, Places, Sealer, Tenants, testing};

struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir() -> Dir {
    let p = std::env::temp_dir().join(format!("cf-platform-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&p).unwrap();
    Dir(p)
}

fn company(owner: &str) -> Company {
    Company {
        name: "Care Clinics".into(),
        code: "CC".into(),
        clinic_name: "Care Clinic".into(),
        clinic_code: "CCM".into(),
        owner_name: "Owner".into(),
        owner_email: owner.into(),
        owner_password: "owner-pass-1".into(),
    }
}

/// A short random tag, so databases made on a shared test server never clash between runs.
fn tag() -> String {
    clinicflow_domain::new_id().replace('-', "")[20..28].to_lowercase().replace(|c: char| c.is_ascii_digit(), "x")
}

async fn signed_in(control: &Db, email: &str, password: &str) -> (String, platform::Admin) {
    match platform::login(control, email, password).await.unwrap() {
        platform::SignedIn::Yes(token, admin) => (token, admin),
        platform::SignedIn::Code(_) => panic!("no second step was set up"),
    }
}

#[tokio::test]
async fn super_admin_sign_in() {
    let d = dir();
    let control = Db::connect(&testing::database_url(&d.0, "control").await.unwrap(), "t").await.unwrap();
    control.migrate_control().await.unwrap();
    assert!(platform::add_admin(&control, "x@y", "X", "short").await.is_err(), "10 characters at least");
    assert!(platform::ensure_first_admin(&control, "Root@Example.com", "Root", "a-long-password").await.unwrap());
    assert!(!platform::ensure_first_admin(&control, "other@example.com", "Other", "a-long-password").await.unwrap(), "only the first time");
    assert!(platform::login(&control, "root@example.com", "wrong-password").await.is_err());
    let (token, admin) = signed_in(&control, "root@example.com", "a-long-password").await;
    assert_eq!(admin.email, "root@example.com");
    assert_eq!(platform::admin_by_token(&control, &token).await.unwrap().id, admin.id);
    // A second super admin, switched off again; and a new password, which ends the other sign-ins.
    let second = platform::add_admin(&control, "Two@example.com", "Two", "another-long-one").await.unwrap();
    assert!(platform::add_admin(&control, "two@example.com", "Two", "another-long-one").await.is_err());
    let (two, _) = signed_in(&control, "two@example.com", "another-long-one").await;
    assert!(platform::switch_admin(&control, &admin.id, &admin.id, false).await.is_err());
    platform::switch_admin(&control, &admin.id, &second, false).await.unwrap();
    assert!(platform::admin_by_token(&control, &two).await.is_err());
    assert!(platform::login(&control, "two@example.com", "another-long-one").await.is_err());
    let (other, _) = signed_in(&control, "root@example.com", "a-long-password").await;
    assert!(platform::change_password(&control, &admin.id, &token, "wrong", "a-newer-password").await.is_err());
    platform::change_password(&control, &admin.id, &token, "a-long-password", "a-newer-password").await.unwrap();
    assert!(platform::admin_by_token(&control, &other).await.is_err());
    assert!(platform::admin_by_token(&control, &token).await.is_ok());
    assert!(platform::login(&control, "root@example.com", "a-long-password").await.is_err());
    platform::logout(&control, &token).await.unwrap();
    assert!(platform::admin_by_token(&control, &token).await.is_err());
    assert!(platform::audit_list(&control, None, 10).await.unwrap().iter().any(|a| a.action == "login"));
}

#[tokio::test]
async fn companies_in_common_and_own_databases_and_moving_out() {
    let Some(server) = testing::postgres_server() else {
        eprintln!("skipped: set CF_TEST_POSTGRES to run");
        return;
    };
    let d = dir();
    let control = Db::connect(&testing::database_url(&d.0, "control").await.unwrap(), "t").await.unwrap();
    control.migrate_control().await.unwrap();
    let common = testing::database_url(&d.0, "common").await.unwrap();
    let tenants = Tenants::new(control.clone(), Sealer::from_base64(&Sealer::generate_base64()).unwrap())
        .with_places(Places { shared: Some(common.clone()), server: Some(server.clone()) });
    let t = tag();
    let (one, two, own) = (format!("care-{t}"), format!("cure-{t}"), format!("own-{t}"));

    // Two companies in the common database: each in its own schema, unable to see the other's rows.
    let a = tenants.create_company(&one, "booking,billing", 1, &Place::Shared, &company("owner@one"), None).await.unwrap();
    assert_eq!((a.database_kind.as_str(), a.status.as_str()), ("shared", "active"));
    assert_eq!(a.schema_name.as_deref(), Some(format!("t_care_{t}").as_str()));
    let b = tenants.create_company(&two, "booking", 1, &Place::Shared, &company("owner@two"), None).await.unwrap();
    let (adb, bdb) = (tenants.db(&a).await.unwrap(), tenants.db(&b).await.unwrap());
    let (_, owner) = auth::login(&adb, "owner@one", "owner-pass-1", "t").await.unwrap();
    assert_eq!(owner.role, "company_admin");
    assert!(auth::login(&bdb, "owner@one", "owner-pass-1", "t").await.is_err(), "company B has no such login");
    let mut tx = adb.begin().await.unwrap();
    patients::create(&mut tx, &patients::NewPatient { name: "Asha".into(), ..Default::default() }, owner.clinic_id.as_deref(), Some(&owner.id)).await.unwrap();
    tx.commit().await.unwrap();
    let count = |db: Db| async move { sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM patients").fetch_one(db.pool()).await.unwrap() };
    assert_eq!(count(adb.clone()).await, 1);
    assert_eq!(count(bdb.clone()).await, 0, "B never sees A's patients");

    // A taken account name, or a bad owner, leaves nothing behind.
    assert!(tenants.create_company(&one, "booking", 1, &Place::Shared, &company("x@y"), None).await.is_err());
    let mut bad = company("bad@x");
    bad.owner_password = "short".into();
    assert!(tenants.create_company(&format!("bad-{t}"), "booking", 1, &Place::Shared, &bad, None).await.is_err());
    assert_eq!(tenants.list().await.unwrap().len(), 2);

    // A company with its own database on our server.
    let c = tenants.create_company(&own, "booking", 1, &Place::OurServer, &company("owner@own"), None).await.unwrap();
    assert_eq!(c.database_kind, "own");
    assert!(c.database_label.as_deref().unwrap().contains(&format!("clinicflow_t_own_{t}")));
    auth::login(&tenants.db(&c).await.unwrap(), "owner@own", "owner-pass-1", "t").await.unwrap();

    // Checking a supplied database: one that already holds a company is ours; a bad address fails without leaking.
    let own_url = clinicflow_store::tenants::postgres_database_url(&server, &format!("clinicflow_t_own_{t}"));
    let check = platform::check_database(&own_url).await;
    assert!(check.ok && check.ours, "{check:?}");
    let bad = platform::check_database("postgres://someone:hunter2@127.0.0.1:1/nothing").await;
    assert!(!bad.ok && !bad.message.contains("hunter2"), "{bad:?}");
    assert!(!platform::check_database("postgresql://u:p@aws-0.pooler.supabase.com:6543/postgres").await.ok);
    let empty = testing::database_url(&d.0, "empty").await.unwrap();
    assert!(platform::check_database(&empty).await.ok);

    // Move company A out of the common database into a supplied (empty) database.
    let moved = tenants.move_to_own(&a.id, &Place::Url { url: empty.clone() }, None).await.unwrap();
    assert_eq!((moved.database_kind.as_str(), moved.status.as_str()), ("own", "active"));
    assert_eq!(moved.old_schema_name.as_deref(), Some(format!("t_care_{t}").as_str()));
    let adb = tenants.db(&moved).await.unwrap();
    assert_eq!(count(adb.clone()).await, 1, "the patient came along");
    auth::login(&adb, "owner@one", "owner-pass-1", "t").await.unwrap();
    assert!(tenants.move_to_own(&a.id, &Place::OurServer, None).await.is_err(), "already in its own database");
    assert_eq!(count(tenants.db(&b).await.unwrap()).await, 0, "B is untouched");

    // A move into a database that is not empty is refused, and B stays in the common database.
    assert!(tenants.move_to_own(&b.id, &Place::Url { url: empty.clone() }, None).await.is_err());
    let b2 = tenants.list().await.unwrap().into_iter().find(|x| x.id == b.id).unwrap();
    assert_eq!((b2.database_kind.as_str(), b2.status.as_str()), ("shared", "active"));

    // Remove the old copy from the common database.
    let done = tenants.remove_old_copy(&a.id, None).await.unwrap();
    assert!(done.old_schema_name.is_none());
    let admin = Db::connect(&common, "t").await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM information_schema.schemata WHERE schema_name = $1")
        .bind(format!("t_care_{t}"))
        .fetch_one(admin.pool())
        .await
        .unwrap();
    assert_eq!(left, 0);

    let o = tenants.overview().await.unwrap();
    assert_eq!((o.companies, o.in_common, o.in_own), (3, 1, 2));
    assert!(o.common_database.unwrap().contains("PostgreSQL"));
    let actions: Vec<String> = platform::audit_list(&control, None, 50).await.unwrap().into_iter().map(|a| a.action).collect();
    for a in ["company.create", "company.move.done", "company.move.failed", "company.remove_old_copy"] {
        assert!(actions.iter().any(|x| x == a), "{a} in {actions:?}");
    }
}
