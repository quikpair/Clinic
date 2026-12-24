//! Port step 8e: SMS and email for patients WhatsApp does not reach, what a patient chose in the portal, and quiet
//! hours; and the request MSG91 gets.

use clinicflow_notify::reach::{FakeReach, Msg91, Sms};
use clinicflow_notify::whatsapp::{Complete, WhatsApp};
use clinicflow_notify::{Config, FakeGraph};
use clinicflow_store::repo::patient_messages::{self as pm, Choices, Tell};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::{demo, report_email};
use clinicflow_store::{Db, Sealer, Tenants, now_ms};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PHONE: &str = "+919544446002";

async fn tell(db: &Db, event: &str, patient: &str, key: &str) {
    let mut tx = db.begin().await.unwrap();
    pm::tell(&mut tx, Tell { event, patient_id: patient, clinic_id: None, detail: "lab order PMN/LAB/2612/0001".into(), key: key.into() }).await.unwrap();
    tx.commit().await.unwrap();
}

/// The latest message: channel, status and reason.
async fn last(db: &Db) -> (String, String, Option<String>) {
    let m = pm::log(db, None, 1).await.unwrap().remove(0);
    (m.channel, m.status, m.error)
}

fn is(channel: &str, status: &str, why: Option<&str>) -> (String, String, Option<String>) {
    (channel.into(), status.into(), why.map(str::to_owned))
}

/// `HH:MM` in India, some minutes from now.
fn clock(minutes: i64) -> String {
    let m = ((now_ms() + 19_800_000) / 60_000 + minutes).rem_euclid(24 * 60);
    format!("{:02}:{:02}", m / 60, m % 60)
}

#[tokio::test]
async fn the_next_way_when_whatsapp_does_not_reach() {
    let p = std::env::temp_dir().join(format!("cf-reach-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&p).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&p, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking,billing,whatsapp,patient_portal", 1).await.unwrap();
    let reach = Arc::new(FakeReach::default());
    let graph = Arc::new(FakeGraph { refuse_send: true, ..Default::default() });
    let wa = WhatsApp::new(Config::fake(), graph, tenants.clone()).with_reach(Some(reach.clone()), Some(reach.clone()), Some("https://clinic.example/".into()));
    let t = tenants.by_slug("alshifa").await.unwrap();
    let db = tenants.db(&t).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let new = NewPatient { name: "Joseph Varghese".into(), phone: Some(PHONE.into()), email: Some("joseph@example.com".into()), ..Default::default() };
    let joseph = patients::create(&mut tx, &new, None, None).await.unwrap().id;
    tx.commit().await.unwrap();

    // No WhatsApp number: by SMS, with the way to the portal.
    tell(&db, "lab.report_released", &joseph, "o1").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await, is("sms", "sent", None));
    assert_eq!(reach.sent(), ["sms 919544446002 reports Joseph|lab order PMN/LAB/2612/0001|the clinic|https://clinic.example/p/alshifa"]);
    // Some messages never cost an SMS; this one goes by email.
    tell(&db, "payment.received", &joseph, "r1").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await, is("email", "sent", None));
    assert!(reach.sent()[1].starts_with("mail joseph@example.com the clinic We received your payment Hello Joseph,"), "{:?}", reach.sent());
    tell(&db, "encounter.arrived", &joseph, "e1").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await, is("whatsapp", "skipped", Some("WhatsApp is not connected")));

    // WhatsApp refuses the number: SMS again. With SMS off at the clinic: email.
    let c = Complete {
        code: "abc".into(),
        waba_id: "waba1".into(),
        phone_number_id: Some("pn1".into()),
        business_id: None,
        pin: Some("123456".into()),
        coexistence: false,
    };
    wa.complete(&t, &c).await.unwrap();
    tell(&db, "lab.report_released", &joseph, "o2").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await, is("sms", "sent", None));
    let mut tx = db.begin().await.unwrap();
    pm::set_way(&mut tx, "sms", false).await.unwrap();
    assert!(pm::set_way(&mut tx, "whatsapp", false).await.is_err());
    tx.commit().await.unwrap();
    tell(&db, "lab.report_released", &joseph, "o3").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await, is("email", "sent", None));
    // Nothing left to try: WhatsApp's own reason.
    tell(&db, "encounter.arrived", &joseph, "e2").await;
    wa.run_outbox(&db).await.unwrap();
    let (channel, status, why) = last(&db).await;
    assert_eq!((channel.as_str(), status.as_str()), ("whatsapp", "failed"));
    assert!(why.unwrap().contains("not on WhatsApp"));

    // What the patient chose.
    let off = |o: &[&str]| Choices { off: o.iter().map(|s| (*s).to_owned()).collect(), ..Default::default() };
    pm::set_choices(&db, PHONE, &off(&["reports", "email"])).await.unwrap();
    tell(&db, "lab.report_released", &joseph, "o4").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await, is("whatsapp", "skipped", Some("The patient does not want these messages")));
    pm::set_choices(&db, PHONE, &off(&["whatsapp", "email"])).await.unwrap();
    tell(&db, "lab.report_released", &joseph, "o5").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await, is("whatsapp", "skipped", Some("The patient does not want WhatsApp messages")));
    assert!(pm::set_choices(&db, PHONE, &off(&["everything"])).await.is_err());
    assert!(pm::set_choices(&db, PHONE, &Choices { quiet_from: Some("21:00".into()), ..Default::default() }).await.is_err());

    // Quiet hours: a report waits, the queue does not; when they are over the report goes.
    let quiet = Choices { quiet_from: Some(clock(-60)), quiet_to: Some(clock(60)), ..Default::default() };
    pm::set_choices(&db, "9544446002", &quiet).await.unwrap();
    assert_eq!(pm::choices(&db, PHONE).await.unwrap(), quiet);
    let before = reach.sent().len();
    tell(&db, "lab.report_released", &joseph, "o6").await;
    wa.run_outbox(&db).await.unwrap();
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await.1, "queued");
    assert_eq!(reach.sent().len(), before);
    let (at, tries): (i64, i64) =
        sqlx::query_as("SELECT run_at, attempts FROM outbox WHERE dedupe_key = 'pm:lab.report_released:o6'").fetch_one(db.pool()).await.unwrap();
    assert!((58..=60).contains(&((at - now_ms()) / 60_000)) && tries == 0, "{at} {tries}");
    let mut tx = db.begin().await.unwrap();
    pm::set_way(&mut tx, "sms", true).await.unwrap();
    tx.commit().await.unwrap();
    tell(&db, "queue.token_called", &joseph, "q1").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(last(&db).await, is("sms", "sent", None));
    pm::set_choices(&db, PHONE, &Choices::default()).await.unwrap();
    sqlx::query("UPDATE outbox SET run_at = 0 WHERE dedupe_key = 'pm:lab.report_released:o6'").execute(db.pool()).await.unwrap();
    wa.run_outbox(&db).await.unwrap();
    assert!(pm::log(&db, None, 50).await.unwrap().iter().all(|m| m.status != "queued"));

    // Sign-in codes by SMS when WhatsApp cannot.
    assert!(wa.can_send_codes(&db).await.unwrap());
    wa.send_code(&db, PHONE, "123456").await.unwrap();
    assert_eq!(reach.sent().last().unwrap(), "sms +919544446002 otp 123456");
    let _ = std::fs::remove_dir_all(p);
}

/// Port step 9g: reports by email go to people who asked and may still see them, once for each period.
#[tokio::test]
async fn reports_by_email() {
    let p = std::env::temp_dir().join(format!("cf-report-mail-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&p).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&p, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking,billing", 1).await.unwrap();
    let reach = Arc::new(FakeReach::default());
    let wa = WhatsApp::new(Config::fake(), Arc::new(FakeGraph::default()), tenants.clone()).with_reach(None, Some(reach.clone()), None);
    let db = tenants.db(&tenants.by_slug("alshifa").await.unwrap()).await.unwrap();
    demo::seed(&db).await.unwrap();
    for who in ["owner@demo", "nurse@demo"] {
        let id: String = sqlx::query_scalar(&db.sql("SELECT id FROM users WHERE email = ?")).bind(who).fetch_one(db.pool()).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        report_email::set(&mut tx, &id, &["month".to_owned(), "day".to_owned()]).await.unwrap();
        assert!(report_email::set(&mut tx, &id, &["hour".to_owned()]).await.is_err());
        tx.commit().await.unwrap();
        assert_eq!(report_email::of(&db, &id).await.unwrap(), ["day", "month"]);
    }
    let today = clinicflow_store::today();
    let evening = clinicflow_store::day_ms(&today) + 21 * 3_600_000 + 60_000;
    let n = report_email::sweep(&db, evening).await.unwrap();
    assert!(n == 2 || (n == 4 && today.ends_with("-01")), "{n}");
    assert_eq!(report_email::sweep(&db, evening + 300_000).await.unwrap(), 0, "once");
    wa.run_outbox(&db).await.unwrap();
    let sent: Vec<String> = reach.sent().into_iter().filter(|m| m.contains("Day report")).collect();
    // The nurse may not see reports.
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].starts_with("mail owner@demo ClinicFlow Day report: ") && sent[0].contains("\nVisits: ") && sent[0].contains(" before)"), "{sent:?}");
    // A day with nothing to tell sends nothing.
    let owner: String = sqlx::query_scalar("SELECT id FROM users WHERE email = 'owner@demo'").fetch_one(db.pool()).await.unwrap();
    assert!(report_email::letter(&db, &owner, "day", "2020-01-05", "2020-01-05").await.unwrap().is_none());
    let _ = std::fs::remove_dir_all(p);
}

/// Answer one request with `body`; returns what was asked.
async fn once(listener: tokio::net::TcpListener, body: &'static str) -> String {
    let (mut s, _) = listener.accept().await.unwrap();
    let mut got = vec![];
    let mut buf = [0u8; 4096];
    loop {
        let n = s.read(&mut buf).await.unwrap();
        got.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&got);
        if n == 0 || text.ends_with("\"tpl9\"}") {
            break;
        }
    }
    s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes())
        .await
        .unwrap();
    String::from_utf8(got).unwrap()
}

#[tokio::test]
async fn msg91_gets_the_approved_template() {
    for (answer, good) in [(r#"{"type":"success","message":"id1"}"#, true), (r#"{"type":"error","message":"template not approved"}"#, false)] {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sms = Msg91::new(&format!("http://{}/api/v5", l.local_addr().unwrap()), "test-key", [("queue", "tpl9".to_owned())].into());
        assert!(sms.ready("queue") && !sms.ready("billing"));
        let vars = [("name", "Ravi"), ("detail", "token M3")];
        let (asked, r) = tokio::join!(once(l, answer), sms.send("+919544446002", "queue", &vars));
        assert!(asked.starts_with("POST /api/v5/flow/ ") && asked.contains("authkey: test-key"), "{asked}");
        assert!(asked.contains(r#""template_id":"tpl9""#) && asked.contains(r#""mobiles":"919544446002""#) && asked.contains(r#""detail":"token M3""#));
        match r {
            Ok(()) => assert!(good),
            Err(e) => assert!(!good && e.permanent && e.message.contains("template not approved")),
        }
    }
}
