//! Port step 9e: asked once to rate a visit 2 hours after it, rated from WhatsApp or the portal once and only by the
//! patient's own number; messages go to a signed-in phone with notifications on, else by WhatsApp. SQLite, or Postgres
//! with CF_TEST_POSTGRES.

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use clinicflow_notify::push::{self, Post};
use clinicflow_notify::whatsapp::{Complete, WhatsApp};
use clinicflow_notify::{Config, FakeGraph};
use clinicflow_store::repo::patient_messages::{self as pm, Tell};
use clinicflow_store::repo::{demo, feedback, portal, reminders, reports};
use clinicflow_store::{Db, Sealer, StoreError, Tenants, day_ms, today};
use serde_json::json;
use std::sync::{Arc, Mutex};

const PHONE: &str = "+919811100001";
const HOUR: i64 = 3_600_000;

/// A push service that answers what it is told and remembers what it got.
#[derive(Default)]
struct FakePush {
    status: Mutex<u16>,
    got: Mutex<Vec<(String, String, Vec<u8>)>>,
}

#[async_trait]
impl Post for FakePush {
    async fn post(&self, endpoint: &str, authorization: &str, _ttl: i64, body: Vec<u8>) -> Result<u16, String> {
        self.got.lock().unwrap().push((endpoint.into(), authorization.into(), body));
        Ok(*self.status.lock().unwrap())
    }
}

async fn tell(db: &Db, patient: &str, key: &str) -> pm::Sent {
    let mut tx = db.begin().await.unwrap();
    let t = Tell { event: "queue.token_called", patient_id: patient, clinic_id: None, detail: "token M3".into(), key: key.into() };
    pm::tell(&mut tx, t).await.unwrap();
    tx.commit().await.unwrap();
    pm::log(db, Some(patient), 1).await.unwrap().remove(0)
}

#[tokio::test]
async fn rated_once_and_told_on_the_phone() {
    let dir = std::env::temp_dir().join(format!("cf-fp-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&dir, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    let t = tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking,whatsapp,patient_portal", 1).await.unwrap();
    let db = tenants.db(&t).await.unwrap();
    demo::seed(&db).await.unwrap();
    let (graph, service) = (Arc::new(FakeGraph::default()), Arc::new(FakePush { status: Mutex::new(201), ..Default::default() }));
    let wa = WhatsApp::new(Config::fake(), graph.clone(), tenants.clone()).with_push(service.clone());

    // One patient with two finished visits today, the later one ended at 09:00.
    let (me, clinic): (String, String) =
        sqlx::query_as("SELECT id, registered_clinic_id FROM patients ORDER BY mrn LIMIT 1").fetch_one(db.pool()).await.unwrap();
    let doctor: String = sqlx::query_scalar("SELECT id FROM practitioners ORDER BY name LIMIT 1").fetch_one(db.pool()).await.unwrap();
    sqlx::query(&db.sql("UPDATE patients SET phone_e164 = ? WHERE id = ?")).bind(PHONE).bind(&me).execute(db.pool()).await.unwrap();
    sqlx::query("UPDATE encounters SET status = 'cancelled' WHERE status = 'finished'").execute(db.pool()).await.unwrap();
    let nine = day_ms(&today()) + 9 * HOUR;
    let mut visits = vec![];
    for (no, ended) in [("T1", nine - HOUR), ("T2", nine)] {
        let id = clinicflow_domain::new_id();
        let q = db.sql(
            "INSERT INTO encounters (id, encounter_no, clinic_id, practitioner_id, patient_id, class, type, source, status, priority, visit_date, ended_at, created_at, \
             version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 'AMB', 'consultation', 'walk_in', 'finished', 'normal', ?, ?, 0, 1, 0, 'test')",
        );
        sqlx::query(&q).bind(&id).bind(no).bind(&clinic).bind(&doctor).bind(&me).bind(today()).bind(ended).execute(db.pool()).await.unwrap();
        visits.push(id);
    }

    // Asked from 2 hours after, in the daytime, once.
    assert_eq!(reminders::ask_feedback(&db, nine + HOUR / 2).await.unwrap(), 0);
    assert_eq!(reminders::ask_feedback(&db, nine + 14 * HOUR).await.unwrap(), 0, "not at night");
    assert_eq!(reminders::ask_feedback(&db, nine + 3 * HOUR).await.unwrap(), 2);
    assert_eq!(reminders::ask_feedback(&db, nine + 3 * HOUR).await.unwrap(), 0);

    // WhatsApp: the template carries the visit, the tap gives a list, the choice is kept.
    let c = Complete { code: "abc".into(), waba_id: "w1".into(), phone_number_id: Some("pn1".into()), business_id: None, pin: None, coexistence: false };
    wa.complete(&t, &c).await.unwrap();
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(graph.calls().iter().filter(|c| *c == "send pn1 919811100001 template").count(), 2);
    let sent: Vec<String> = sqlx::query_scalar("SELECT payload FROM whatsapp_messages WHERE type = 'template'").fetch_all(db.pool()).await.unwrap();
    assert!(sent.iter().any(|p| p.contains(&format!("feedback:{}", visits[0]))));
    let tap = async |n: i64, from: &str, message: serde_json::Value| {
        let mut m = message;
        m["id"] = json!(format!("wamid.{n}"));
        m["from"] = json!(from);
        m["timestamp"] = json!("1766400000");
        let hook = json!({"entry": [{"id": "w1", "changes": [{"field": "messages", "value": {"metadata": {"phone_number_id": "pn1"}, "messages": [m]}}]}]});
        for ev in clinicflow_domain::whatsapp::parse_webhook(&hook) {
            clinicflow_store::repo::whatsapp::inbox_insert(&db, &ev.dedupe_key(), ev.kind(), &serde_json::to_value(&ev).unwrap()).await.unwrap();
        }
        wa.process_inbox(&db).await.unwrap();
        wa.run_outbox(&db).await.unwrap();
    };
    tap(1, "919811100001", json!({"type": "button", "button": {"text": "Rate my visit", "payload": format!("feedback:{}", visits[0])}})).await;
    assert!(graph.calls().iter().any(|c| c == "send pn1 919811100001 interactive"));
    let choose = |n: i64| json!({"type": "interactive", "interactive": {"list_reply": {"id": format!("rate:{}:{n}", visits[0]), "title": "stars"}}});
    tap(2, "919822200002", choose(1)).await;
    let count = async || sqlx::query_scalar::<_, i64>("SELECT CAST(COUNT(*) AS BIGINT) FROM visit_feedback").fetch_one(db.pool()).await.unwrap();
    assert_eq!(count().await, 0, "another number cannot rate it");
    tap(3, "919811100001", choose(5)).await;
    tap(4, "919811100001", choose(1)).await;
    let kept: (i64, String) = sqlx::query_as("SELECT rating, channel FROM visit_feedback").fetch_one(db.pool()).await.unwrap();
    assert_eq!(kept, (5, "whatsapp".into()));

    // Portal: the last visit is offered, rated once, with a comment.
    assert_eq!(portal::overview(&db, PHONE, &me).await.unwrap().rate.unwrap().encounter_id, visits[1]);
    assert!(feedback::rate(&db, PHONE, &visits[1], 6, None, "portal").await.is_err());
    assert!(matches!(feedback::rate(&db, "+919822200002", &visits[1], 3, None, "portal").await, Err(StoreError::NotFound)));
    feedback::rate(&db, PHONE, &visits[1], 4, Some(" Long wait, kind doctor "), "portal").await.unwrap();
    assert!(matches!(feedback::rate(&db, PHONE, &visits[1], 4, None, "portal").await, Err(StoreError::Conflict(_))));
    assert!(portal::overview(&db, PHONE, &me).await.unwrap().rate.is_none());
    let p = reports::Period::new(&today(), &today(), None, &None).unwrap();
    let table = reports::table(&db, "feedback", &p).await.unwrap();
    assert_eq!(table.rows.len(), 2);
    assert!(table.note.starts_with("Average 4.5 of 5 (2)"), "{}", table.note);
    assert!(table.csv().contains("\"Long wait, kind doctor\""));
    assert!(reports::table(&db, "doctors", &p).await.unwrap().csv().contains("4.5 of 5 (2)"));
    let mut tx = db.begin().await.unwrap();
    assert!(feedback::set_review_url(&mut tx, "javascript:alert(1)").await.is_err());
    feedback::set_review_url(&mut tx, "https://g.page/r/abc/review").await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(feedback::review_url(&db).await.unwrap().as_deref(), Some("https://g.page/r/abc/review"));

    // Notifications: the phone's own keys (those of the RFC 8291 example), only at a browser's push service.
    let phone = portal::Phone {
        endpoint: "https://fcm.googleapis.com/fcm/send/abc".into(),
        p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4".into(),
        auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
        link: String::new(),
    };
    push::check(&phone).unwrap();
    assert!(push::check(&portal::Phone { endpoint: "https://127.0.0.1/x".into(), ..phone.clone() }).is_err());
    assert!(push::check(&portal::Phone { p256dh: B64.encode([4u8; 65]), ..phone.clone() }).is_err());
    assert!(portal::push_on(&db, "pat_nobody", &phone, "/p/alshifa").await.is_err());
    portal::code_send(&db, PHONE, "222222").await.unwrap();
    portal::sign_in(&db, PHONE, "222222", "pat_a").await.unwrap();
    portal::push_on(&db, "pat_a", &phone, "/p/alshifa").await.unwrap();
    portal::push_on(&db, "pat_a", &phone, "/p/alshifa").await.unwrap();
    assert_eq!(portal::phones_of(&db, PHONE).await.unwrap().len(), 1);

    let templates = || graph.calls().iter().filter(|c| c.ends_with("template")).count();
    let before = templates();
    tell(&db, &me, "k1").await;
    wa.run_outbox(&db).await.unwrap();
    let m = pm::log(&db, Some(&me), 1).await.unwrap().remove(0);
    assert_eq!((m.status.as_str(), m.channel.as_str()), ("sent", "push"));
    assert_eq!(templates(), before, "not by WhatsApp too");
    let key = wa.push_key().await.unwrap();
    {
        let got = service.got.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert!(got[0].1.contains(&format!("k={key}")), "one key pair, kept");
        assert!(!String::from_utf8_lossy(&got[0].2).contains("token M3"), "sealed");
    }

    // The service is down: WhatsApp instead, the phone is kept. The phone is gone: forgotten.
    *service.status.lock().unwrap() = 503;
    tell(&db, &me, "k2").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(templates(), before + 1);
    assert_eq!(portal::phones_of(&db, PHONE).await.unwrap().len(), 1);
    *service.status.lock().unwrap() = 410;
    tell(&db, &me, "k3").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(templates(), before + 2);
    assert!(portal::phones_of(&db, PHONE).await.unwrap().is_empty());

    // Signing out stops them.
    portal::push_on(&db, "pat_a", &phone, "/p/alshifa").await.unwrap();
    portal::sign_out(&db, "pat_a", false).await.unwrap();
    assert!(portal::phones_of(&db, PHONE).await.unwrap().is_empty());
    let left: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM portal_push").fetch_one(db.pool()).await.unwrap();
    assert_eq!(left, 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// Staff: a device gets the kinds its owner wants, without names, until it signs out.
#[tokio::test]
async fn staff_choose_what_reaches_their_devices() {
    use clinicflow_store::repo::notifications::{self, New, To};
    use clinicflow_store::repo::{auth, staff_push};
    let dir = std::env::temp_dir().join(format!("cf-sp-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&dir, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    let t = tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "lab", 1).await.unwrap();
    let db = tenants.db(&t).await.unwrap();
    demo::seed(&db).await.unwrap();
    let service = Arc::new(FakePush { status: Mutex::new(201), ..Default::default() });
    let wa = WhatsApp::new(Config::fake(), Arc::new(FakeGraph::default()), tenants.clone()).with_push(service.clone());
    let (token, doctor) = auth::login(&db, "doctor@demo", "demo1234", "d1").await.unwrap();
    let phone = portal::Phone {
        endpoint: "https://fcm.googleapis.com/fcm/send/staff".into(),
        p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4".into(),
        auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
        link: String::new(),
    };
    let news = async |kind: &str, urgent: bool| {
        let mut tx = db.begin().await.unwrap();
        let n = New { to: To::User(&doctor.id), clinic_id: None, kind, title: "Asha".into(), body: "Asha".into(), action_url: None, urgent };
        notifications::notify(&mut tx, n).await.unwrap();
        tx.commit().await.unwrap();
        wa.run_outbox(&db).await.unwrap();
        service.got.lock().unwrap().len()
    };
    assert_eq!(news("lab.report", false).await, 0, "no device yet");
    staff_push::turn_on(&db, &doctor.id, &token, &phone).await.unwrap();
    assert!(staff_push::is_on(&db, &token).await.unwrap());
    assert_eq!(news("lab.report", false).await, 1);

    let kinds = staff_push::choices(&db, &doctor.id, &doctor.role_list()).await.unwrap();
    assert!(kinds.iter().all(|k| k.on && k.key != "money"), "{kinds:?}");
    assert!(staff_push::choose(&db, &doctor.id, &["nonsense".into()]).await.is_err());
    staff_push::choose(&db, &doctor.id, &["lab".into()]).await.unwrap();
    assert_eq!(news("lab.report", false).await, 1, "not wanted");
    assert_eq!(news("lab.critical", true).await, 2, "urgent always comes");
    assert_eq!(news("radiology.report", false).await, 3);
    assert_eq!(notifications::for_user(&db, &doctor.id, 50).await.unwrap().iter().filter(|n| n.title == "Asha").count(), 5, "the bell has all");

    // Words only, and nothing once it was read.
    let mine = notifications::for_user(&db, &doctor.id, 50).await.unwrap();
    let critical = mine.iter().find(|n| n.kind == "lab.critical").unwrap();
    let (title, phones) = staff_push::message(&db, &critical.id).await.unwrap().unwrap();
    assert_eq!((title.as_str(), phones.len()), ("Urgent: Critical lab result", 1));
    notifications::mark_read(&db, &doctor.id, &critical.id).await.unwrap();
    assert!(staff_push::message(&db, &critical.id).await.unwrap().is_none());

    auth::logout(&db, &token).await.unwrap();
    assert_eq!(news("radiology.report", false).await, 3, "signed out");
    let _ = std::fs::remove_dir_all(dir);
}
