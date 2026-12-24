//! Port step 8a: messages to patients through the WhatsApp worker against the fake Meta Graph — the approved
//! template for the event, the message log moving to sent, once only; skipped when WhatsApp is not connected,
//! when the event is switched off, or without a phone number.

use clinicflow_notify::whatsapp::{Complete, WhatsApp};
use clinicflow_notify::{Config, FakeGraph};
use clinicflow_store::repo::patient_messages::{self as pm, Tell};
use clinicflow_store::repo::patients::{self, NewPatient};
use clinicflow_store::repo::{demo, prescription};
use clinicflow_store::{Db, Sealer, Tenants};
use std::sync::Arc;

async fn patient(db: &Db, name: &str, phone: Option<&str>) -> String {
    let mut tx = db.begin().await.unwrap();
    let p = patients::create(&mut tx, &NewPatient { name: name.into(), phone: phone.map(String::from), ..Default::default() }, None, None).await.unwrap();
    tx.commit().await.unwrap();
    p.id
}

async fn tell(db: &Db, event: &str, patient: &str, key: &str) {
    let mut tx = db.begin().await.unwrap();
    pm::tell(&mut tx, Tell { event, patient_id: patient, clinic_id: None, detail: "lab order PMN/LAB/2612/0001".into(), key: key.into() }).await.unwrap();
    tx.commit().await.unwrap();
}

/// The latest message's status and reason.
async fn status(db: &Db) -> (String, Option<String>) {
    let m = pm::log(db, None, 1).await.unwrap().remove(0);
    (m.status, m.error)
}

#[tokio::test]
async fn patients_told_by_template() {
    let p = std::env::temp_dir().join(format!("cf-pm-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&p).unwrap();
    let url = |n: &'static str| clinicflow_store::testing::database_url(&p, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking,billing,whatsapp", 1).await.unwrap();
    let graph = Arc::new(FakeGraph::default());
    let wa = WhatsApp::new(Config::fake(), graph.clone(), tenants.clone());
    let t = tenants.by_slug("alshifa").await.unwrap();
    let db = tenants.db(&t).await.unwrap();

    let joseph = patient(&db, "Joseph Varghese", Some("+919544446002")).await;
    let nophone = patient(&db, "Abdul Salam", None).await;

    // Not connected yet: recorded, then skipped by the worker.
    tell(&db, "lab.report_released", &joseph, "o1").await;
    assert_eq!(status(&db).await.0, "queued");
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(status(&db).await, ("skipped".into(), Some("WhatsApp is not connected".into())));

    wa.complete(
        &t,
        &Complete {
            code: "abc".into(),
            waba_id: "waba1".into(),
            phone_number_id: Some("pn1".into()),
            business_id: None,
            pin: Some("123456".into()),
            coexistence: false,
        },
    )
    .await
    .unwrap();
    wa.run_outbox(&db).await.unwrap();

    // Connected: the approved template with name, detail and clinic; sent once only.
    tell(&db, "lab.report_released", &joseph, "o2").await;
    tell(&db, "lab.report_released", &joseph, "o2").await;
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(status(&db).await.0, "sent");
    let sends: Vec<String> = graph.calls().into_iter().filter(|c| c.starts_with("send")).collect();
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert_eq!(sends[0], "send pn1 919544446002 template");
    assert_eq!(pm::log(&db, None, 50).await.unwrap().len(), 2);

    // No phone, or switched off: skipped with the reason, nothing queued.
    tell(&db, "lab.report_released", &nophone, "o3").await;
    assert_eq!(status(&db).await, ("skipped".into(), Some("No phone number".into())));
    let mut tx = db.begin().await.unwrap();
    pm::set_switch(&mut tx, "payment.received", false).await.unwrap();
    assert!(pm::set_switch(&mut tx, "made.up", false).await.is_err());
    tx.commit().await.unwrap();
    tell(&db, "payment.received", &joseph, "r1").await;
    assert_eq!(status(&db).await, ("skipped".into(), Some("Switched off in Settings".into())));
    assert!(!pm::switches(&db).await.unwrap().iter().find(|s| s.event == "payment.received").unwrap().on);
    wa.run_outbox(&db).await.unwrap();
    assert_eq!(graph.calls().into_iter().filter(|c| c.starts_with("send")).count(), 1);

    // A prescription goes as a PDF on the template, made from the visit when it is sent; again only on a new press.
    demo::seed(&db).await.unwrap();
    let one = "SELECT e.id FROM encounters e JOIN patients p ON p.id = e.patient_id WHERE p.phone_e164 IS NOT NULL AND e.status";
    let done: String = sqlx::query_scalar(&format!("{one} = 'finished' LIMIT 1")).fetch_one(db.pool()).await.unwrap();
    let open: String = sqlx::query_scalar(&format!("{one} <> 'finished' LIMIT 1")).fetch_one(db.pool()).await.unwrap();
    assert!(prescription::send(&db, &open, "u1").await.is_err(), "the visit goes on");
    for uploads in [1, 2] {
        prescription::send(&db, &done, "u1").await.unwrap();
        assert!(prescription::send(&db, &done, "u1").await.is_err(), "already on its way");
        wa.run_outbox(&db).await.unwrap();
        assert_eq!(status(&db).await.0, "sent");
        let files: Vec<String> = graph.calls().into_iter().filter(|c| c.starts_with("upload")).collect();
        assert_eq!(files.len(), uploads);
        assert!(files[0].starts_with("upload pn1 Prescription ") && files[0].ends_with(".pdf application/pdf pdf=true"), "{files:?}");
    }

    // Templates: nothing asked yet, then all sent for approval at once; Meta's answers come back in words.
    let count = |l: &clinicflow_notify::templates::List, s: &str| l.rows.iter().filter(|r| r.status == s).count();
    let all = clinicflow_notify::templates::WANTED.len();
    let l = wa.templates(&t).await.unwrap();
    assert_eq!((l.rows.len(), l.to_send, count(&l, "missing")), (all, all, all));
    let done = wa.submit_templates(&t, None).await.unwrap();
    assert_eq!((done.sent, done.failed.len()), (all, 0));
    assert!(graph.calls().contains(&"sample_file prescription.pdf pdf=true".to_owned()));
    for row in graph.templates.lock().unwrap().iter_mut() {
        let name = row["name"].as_str().unwrap().to_owned();
        row["status"] = (if name == "cf_dues_reminder" { "REJECTED" } else { "APPROVED" }).into();
        row["rejected_reason"] = (if name == "cf_dues_reminder" { "INVALID_FORMAT" } else { "NONE" }).into();
        if name == "cf_lab_report" {
            // As approved for today's app: a button with the clinic's name in its address.
            let button = serde_json::json!({"type": "URL", "text": "View report", "url": "https://x/p/{{1}}"});
            row["components"] = serde_json::json!([{"type": "BUTTONS", "buttons": [button]}]);
        }
    }
    let l = wa.check_templates(&t).await.unwrap();
    assert_eq!((count(&l, "approved"), count(&l, "rejected"), l.to_send), (all - 1, 1, 1));
    assert_eq!(l.rows.iter().find(|r| r.name == "cf_dues_reminder").unwrap().reason.as_deref(), Some("INVALID_FORMAT"));
    let waba = clinicflow_store::repo::whatsapp::templates(&db, "waba1").await.unwrap();
    assert_eq!(
        waba.iter().filter(|t| t.link.is_some()).map(|t| (t.name.as_str(), t.link.as_deref())).collect::<Vec<_>>(),
        [("cf_lab_report", Some("alshifa"))]
    );
    // The rejected one is changed, not made again; one deleted at Meta is missing here too.
    assert_eq!(wa.submit_templates(&t, None).await.unwrap().sent, 1);
    assert!(graph.calls().contains(&"edit_template tpl-cf_dues_reminder".to_owned()));
    graph.templates.lock().unwrap().retain(|r| r["name"] != "cf_scan_report");
    let l = wa.check_templates(&t).await.unwrap();
    assert_eq!((count(&l, "missing"), count(&l, "waiting")), (1, 1));

    let log = pm::log(&db, Some(&joseph), 10).await.unwrap();
    assert_eq!(log.len(), 3);
    assert_eq!(log.iter().filter(|m| m.status == "sent").count(), 1);
    let _ = std::fs::remove_dir_all(p);
}
