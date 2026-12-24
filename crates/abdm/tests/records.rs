//! Port step 9f against a stand-in for ABDM's gateway: a patient's ABHA is linked (with a check on who it is), signed
//! visits are offered to it, and a record goes out, encrypted for the asker, only on a live consent and only as far as
//! it reaches. SQLite, or Postgres with CF_TEST_POSTGRES.

use clinicflow_abdm::crypto::asker;
use clinicflow_abdm::gateway::{Fake, Profile};
use clinicflow_abdm::service::Abdm;
use clinicflow_store::repo::abdm::{self, ConnectionIn};
use clinicflow_store::repo::{demo, fhir, patient_record};
use clinicflow_store::{Db, Sealer, StoreError, Tenant, Tenants, now_ms, today};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const TOKEN: &str = "a-long-callback-token";
/// The asker's keys published with ABDM's reference tool.
const PRIVATE: &str = "DMxHPri8d7IT23KgLk281zZenMfVHSdeamq0RhwlIBk=";
const PUBLIC: &str = "BAheD5rUqTy4V5xR4/6HWmYpopu5CO+KO8BECS0udNqUTSNo91TIqIIy1A4Vh+F94c+n9vAcwXU2bGcfsI5f69Y=";
const NONCE: &str = "6uj1RdDUbcpI3lVMZvijkMC8Te20O4Bcyz0SyivX8Eg=";

struct World {
    fake: Arc<Fake>,
    abdm: Abdm,
    t: Tenant,
    db: Db,
}

impl World {
    /// ABDM calls us, and the work is done.
    async fn call(&self, path: &str, id: &str, body: Value) -> Option<bool> {
        let r = self.abdm.receive(path, Some("IN-ALSHIFA"), Some(TOKEN), Some(id), body).await.unwrap();
        self.abdm.work(&self.t, &self.db).await.unwrap();
        r
    }
    fn told(&self, operation: &str) -> Vec<Value> {
        self.fake.calls().into_iter().filter(|c| c.0 == operation).map(|c| c.1).collect()
    }
    async fn visit(&self, patient: &str, no: &str, note: &str) -> String {
        let one = async |q: &str| sqlx::query_scalar::<_, String>(q).fetch_one(self.db.pool()).await.unwrap();
        let (clinic, doctor) = (one("SELECT id FROM clinics ORDER BY id LIMIT 1").await, one("SELECT id FROM practitioners ORDER BY name LIMIT 1").await);
        let id = clinicflow_domain::new_id();
        let q = self.db.sql(
            "INSERT INTO encounters (id, encounter_no, clinic_id, practitioner_id, patient_id, class, type, source, status, priority, visit_date, ended_at, created_at, \
             version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 'AMB', 'consultation', 'walk_in', 'finished', 'normal', ?, ?, 0, 1, 0, 'test')",
        );
        sqlx::query(&q).bind(&id).bind(no).bind(&clinic).bind(&doctor).bind(patient).bind(today()).bind(now_ms()).execute(self.db.pool()).await.unwrap();
        let q = self.db.sql(
            "INSERT INTO clinical_notes (id, clinic_id, patient_id, encounter_id, practitioner_id, chief_complaint, advice, status, note_version, finalized_at, \
             created_at, version, updated_at, updated_by_device) VALUES (?, ?, ?, ?, ?, 'Fever <3 days', 'Rest & fluids', ?, 1, ?, 0, 1, 0, 'test')",
        );
        let n = clinicflow_domain::new_id();
        sqlx::query(&q).bind(n).bind(&clinic).bind(patient).bind(&id).bind(&doctor).bind(note).bind(now_ms()).execute(self.db.pool()).await.unwrap();
        id
    }
    async fn status(&self, patient: &str) -> Vec<(String, String)> {
        let mut v: Vec<_> = abdm::visits(&self.db, Some(patient)).await.unwrap().into_iter().map(|v| (v.reference, v.status)).collect();
        v.sort();
        v
    }
}

async fn world(dir: &std::path::Path) -> (World, Tenants) {
    let url = |n: &'static str| clinicflow_store::testing::database_url(dir, n);
    let control = Db::connect(&url("control").await.unwrap(), "cloud").await.unwrap();
    control.migrate_control().await.unwrap();
    let tenants = Tenants::new(control, Sealer::from_base64(&Sealer::generate_base64()).unwrap());
    let t = tenants.create("alshifa", "Al Shifa", &url("alshifa").await.unwrap(), "booking,abdm", 1).await.unwrap();
    let db = tenants.db(&t).await.unwrap();
    demo::seed(&db).await.unwrap();
    let fake = Arc::new(Fake::taking(TOKEN));
    (World { abdm: Abdm::new(fake.clone(), tenants.clone()), fake, t, db }, tenants)
}

fn connection(id: &str) -> ConnectionIn {
    serde_json::from_value(json!({"environment": "sandbox", "client_id": "SBX_1", "client_secret": "very-secret", "hip_id": id})).unwrap()
}

fn consent(id: &str, status: &str, visits: &[&str], types: &[&str], erase: &str) -> Value {
    json!({"notification": {"status": status, "consentId": id, "consentDetail": {
        "consentId": id, "patient": {"id": "asha.k@sbx"}, "purpose": {"text": "Care management", "code": "CAREMGT"}, "hiu": {"id": "HIU-1", "name": "City Hospital"},
        "hiTypes": types, "careContexts": visits.iter().map(|v| json!({"patientReference": "M", "careContextReference": v})).collect::<Vec<_>>(),
        "permission": {"dateRange": {"from": "2020-01-01T00:00:00.000Z", "to": "2099-01-01T00:00:00.000Z"}, "dataEraseAt": erase},
    }}})
}

fn ask(id: &str, transaction: &str) -> Value {
    json!({"transactionId": transaction, "hiRequest": {"consent": {"id": id}, "dateRange": {"from": "2020-01-01T00:00:00.000Z", "to": "2099-01-01T00:00:00.000Z"},
        "dataPushUrl": "https://hiu.example/push", "keyMaterial": {"cryptoAlg": "ECDH", "curve": "Curve25519", "nonce": NONCE, "dhPublicKey": {"keyValue": PUBLIC}}}})
}

fn references(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            out.extend(o.get("reference").and_then(Value::as_str).map(String::from));
            o.values().for_each(|v| references(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| references(v, out)),
        _ => {}
    }
}

#[tokio::test]
async fn records_go_only_on_consent() {
    let dir = std::env::temp_dir().join(format!("cf-abdm-{}", clinicflow_domain::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (w, tenants) = world(&dir).await;
    let (db, fake) = (&w.db, &w.fake);
    let people: Vec<String> = sqlx::query_scalar("SELECT id FROM patients ORDER BY id LIMIT 2").fetch_all(db.pool()).await.unwrap();
    let (me, other) = (&people[0], &people[1]);
    let q = db.sql("UPDATE patients SET full_name = 'Asha K', gender = 'female', birth_date = '1990-05-01', birth_date_estimated = 0 WHERE id = ?");
    sqlx::query(&q).bind(me).execute(db.pool()).await.unwrap();

    // Connecting: nothing works before it; the secret is kept sealed; a facility belongs to one company.
    assert!(matches!(w.abdm.link_patient(db, me, "asha.k@sbx", false, "u").await, Err(StoreError::Conflict(_))));
    assert!(w.abdm.save(&w.t, db, ConnectionIn { client_secret: String::new(), ..connection("IN-ALSHIFA") }).await.is_err());
    *fake.broken.lock().unwrap() = Some("wrong secret".into());
    w.abdm.save(&w.t, db, connection("IN-ALSHIFA")).await.unwrap();
    let c = abdm::connection(db).await.unwrap().unwrap();
    assert_eq!((c.status.as_str(), c.last_error.as_deref()), ("failed", Some("wrong secret")));
    assert!(!c.secret_sealed.contains("very-secret") && !serde_json::to_string(&c).unwrap().contains(&c.secret_sealed));
    *fake.broken.lock().unwrap() = None;
    w.abdm.save(&w.t, db, ConnectionIn { client_secret: String::new(), ..connection("IN-ALSHIFA") }).await.unwrap();
    assert_eq!(abdm::connection(db).await.unwrap().unwrap().status, "verified");
    let rival = tenants.create("rival", "Rival", &clinicflow_store::testing::database_url(&dir, "rival").await.unwrap(), "abdm", 1).await.unwrap();
    let rdb = tenants.db(&rival).await.unwrap();
    assert!(matches!(w.abdm.save(&rival, &rdb, connection("IN-ALSHIFA")).await, Err(StoreError::Conflict(_))));
    assert!(abdm::connection(&rdb).await.unwrap().is_none());

    // Linking: a different person's details need staff to confirm; an unknown or taken ABHA is refused.
    let profile = Profile {
        number: Some("91-1234-5678-9012".into()),
        address: "asha.k@sbx".into(),
        name: "Asha Kumar".into(),
        gender: Some("M".into()),
        year_of_birth: Some(1991),
    };
    fake.profiles.lock().unwrap().insert("asha.k@sbx".into(), profile.clone());
    let first = w.visit(me, "V/1", "final").await;
    w.visit(me, "V/draft", "draft").await;
    let r = w.abdm.link_patient(db, me, "Asha.K@sbx", false, "u").await.unwrap();
    assert_eq!((r.linked, r.differs), (false, vec!["name", "gender", "year_of_birth"]));
    assert_eq!(abdm::abha(db, me).await.unwrap(), abdm::Abha::default());
    assert!(w.abdm.link_patient(db, me, "unknown@sbx", true, "u").await.is_err());
    fake.later.store(true, Ordering::Relaxed);
    assert!(w.abdm.link_patient(db, me, "asha.k@sbx", true, "u").await.unwrap().linked);
    assert!(matches!(w.abdm.link_patient(db, other, "asha.k@sbx", true, "u").await, Err(StoreError::Conflict(_))));

    // The visit waits for the link token, then for ABDM's answer. A draft is not offered.
    assert_eq!(w.status(me).await, [("V/1".to_string(), "pending".to_string())]);
    assert_eq!(w.abdm.offer(db, None, true).await.unwrap(), 0, "asked once, not again while the token is coming");
    assert_eq!(w.told("link-token").len(), 1);
    let id = w.told("link-token")[0]["request_id"].as_str().unwrap().to_owned();
    // This answer names no facility: the request says whose it is.
    let body = json!({"abhaAddress": "asha.k@sbx", "linkToken": "tok-1", "response": {"requestId": id}});
    assert_eq!(w.abdm.receive("api/v3/hip/token/on-generate-token", None, Some(TOKEN), Some("r1"), body).await.unwrap(), Some(true));
    w.abdm.work(&w.t, db).await.unwrap();
    assert_eq!(w.told("link")[0]["token"], "tok-1");
    assert_eq!(w.status(me).await[0].1, "sent");
    let id = w.told("link")[0]["request_id"].clone();
    w.call("api/v3/link/on_carecontext", "r2", json!({"error": {"message": "Token used"}, "response": {"requestId": id}})).await;
    assert_eq!(w.status(me).await[0].1, "failed");
    assert_eq!(w.abdm.offer(db, None, false).await.unwrap(), 0, "not again within the hour");
    fake.later.store(false, Ordering::Relaxed);
    assert_eq!(w.abdm.offer(db, None, true).await.unwrap(), 1, "Link now");
    assert_eq!(w.status(me).await[0].1, "linked");

    // Only ABDM may call: wrong token, unknown facility, other paths. The same call counts once.
    let c1 = consent("C1", "GRANTED", &["V/1", "V/none"], &["OPConsultation"], "2099-01-01T00:00:00.000Z");
    let path = "api/v3/consent/request/hip/notify";
    assert_eq!(w.abdm.receive(path, Some("IN-ALSHIFA"), Some("guess"), Some("x1"), c1.clone()).await.unwrap(), Some(false));
    assert_eq!(w.abdm.receive(path, Some("IN-ALSHIFA"), None, Some("x2"), c1.clone()).await.unwrap(), Some(false));
    assert_eq!(w.abdm.receive(path, Some("IN-OTHER"), Some(TOKEN), Some("x3"), c1.clone()).await.unwrap(), Some(false));
    assert_eq!(w.abdm.receive("api/v3/else", Some("IN-ALSHIFA"), Some(TOKEN), Some("x4"), c1.clone()).await.unwrap(), None);
    assert!(abdm::consents(db).await.unwrap().is_empty());

    // No consent, no record.
    let request = "api/v3/hip/health-information/request";
    w.call(request, "q0", ask("C1", "T0")).await;
    assert_eq!(w.told("hi-on-request")[0]["hiRequest"]["sessionStatus"], "ERRORED");
    assert!(w.told("push").is_empty());

    // Granted: the signed visit goes, readable only with the asker's key; the reference that is not ours does not.
    for _ in 0..2 {
        w.call(path, "n1", c1.clone()).await;
    }
    assert_eq!(w.told("consent-on-notify").len(), 1);
    let kept = abdm::consents(db).await.unwrap().remove(0);
    assert_eq!((kept.patient_id.as_ref(), kept.requester.as_deref()), (Some(me), Some("City Hospital")));
    w.call(request, "q1", ask("C1", "T1")).await;
    let push = w.told("push").remove(0);
    assert_eq!((push["url"].as_str(), &push["body"]["transactionId"], &push["body"]["pageCount"]), (Some("https://hiu.example/push"), &json!("T1"), &json!(1)));
    let entry = &push["body"]["entries"][0];
    assert!(!push.to_string().contains("Fever"));
    let text = asker::open(PRIVATE, NONCE, &push["body"]["keyMaterial"], entry["content"].as_str().unwrap()).expect("the asker can open it");
    let bundle: Value = serde_json::from_slice(&text).unwrap();
    let list = bundle["entry"].as_array().unwrap();
    assert_eq!((&bundle["type"], &list[0]["resource"]["resourceType"]), (&json!("document"), &json!("Composition")));
    assert!(text.windows(18).any(|w| w == b"Fever &lt;3 days</"), "words are escaped");
    let inside: BTreeSet<String> =
        list.iter().map(|e| format!("{}/{}", e["resource"]["resourceType"].as_str().unwrap(), e["resource"]["id"].as_str().unwrap())).collect();
    assert_eq!(inside.len(), list.len());
    let mut named = vec![];
    references(&bundle, &mut named);
    assert!(named.len() > 4 && named.iter().all(|r| inside.contains(r)), "{named:?}");
    assert!(inside.contains(&format!("Patient/{me}")) && inside.contains(&format!("Encounter/{first}")));
    let report = &w.told("hi-notify")[0]["notification"]["statusNotification"];
    assert_eq!(report["sessionStatus"], "TRANSFERRED");
    let states: Vec<_> =
        report["statusResponses"].as_array().unwrap().iter().map(|r| (r["careContextReference"].as_str().unwrap(), r["hiStatus"].as_str().unwrap())).collect();
    assert_eq!(states, [("V/none", "ERRORED"), ("V/1", "DELIVERED")]);
    let opened: Vec<String> = sqlx::query_scalar(&db.sql("SELECT detail FROM patient_access_log WHERE patient_id = ? AND action = 'abdm'"))
        .bind(me)
        .fetch_all(db.pool())
        .await
        .unwrap();
    assert_eq!(opened, ["Visit V/1 sent to City Hospital on the patient's consent (ABDM)"]);

    // Outside the asked dates, of another kind, past its end, or somebody else's visit: nothing goes.
    let sent = || w.told("push").len();
    let mut old = ask("C1", "T2");
    old["hiRequest"]["dateRange"]["to"] = json!("2021-01-01T00:00:00.000Z");
    w.call(request, "q2", old).await;
    w.call(path, "n2", consent("C2", "GRANTED", &["V/1"], &["DiagnosticReport"], "2099-01-01T00:00:00.000Z")).await;
    w.call(request, "q3", ask("C2", "T3")).await;
    w.call(path, "n3", consent("C3", "GRANTED", &["V/1"], &["OPConsultation"], "2021-01-01T00:00:00.000Z")).await;
    w.call(request, "q4", ask("C3", "T4")).await;
    w.abdm.link_patient(db, other, "ravi@sbx", true, "u").await.unwrap();
    w.visit(other, "V/2", "final").await;
    w.abdm.offer(db, None, true).await.unwrap();
    w.call(path, "n4", consent("C4", "GRANTED", &["V/2"], &["OPConsultation"], "2099-01-01T00:00:00.000Z")).await;
    w.call(request, "q5", ask("C4", "T5")).await;
    assert_eq!(sent(), 1);

    // Revoked for good, even if an older "granted" arrives late.
    w.call(path, "n5", json!({"notification": {"status": "REVOKED", "consentId": "C1"}})).await;
    w.call(path, "n6", c1).await;
    w.call(request, "q6", ask("C1", "T6")).await;
    assert_eq!((abdm::consent(db, "C1").await.unwrap().unwrap().status.as_str(), sent()), ("REVOKED", 1));

    // The ABHA off the record: a live consent no longer reaches the visit. Linked again: offered again.
    w.call(path, "n7", consent("C5", "GRANTED", &["V/1"], &["OPConsultation"], "2099-01-01T00:00:00.000Z")).await;
    w.abdm.unlink_patient(db, me, "u").await.unwrap();
    assert!(w.status(me).await.is_empty());
    w.call(request, "q7", ask("C5", "T7")).await;
    assert_eq!(sent(), 1);
    w.abdm.link_patient(db, me, "asha.k@sbx", true, "u").await.unwrap();
    assert_eq!(abdm::abha(db, me).await.unwrap().number.as_deref(), Some("91-1234-5678-9012"));
    w.call(request, "q8", ask("C5", "T8")).await;
    assert_eq!(sent(), 2);

    // Merged into another record: ABHA, visits and consents move along.
    let q = db.sql("UPDATE patient_identifiers SET deleted_at = 1 WHERE patient_id = ? AND system LIKE 'abha%'");
    sqlx::query(&q).bind(other).execute(db.pool()).await.unwrap();
    let m = serde_json::from_value(json!({"keep_id": other, "duplicate_id": me, "reason": "Same person"})).unwrap();
    patient_record::merge(db, &m, None).await.unwrap();
    assert_eq!(abdm::abha(db, other).await.unwrap().address.as_deref(), Some("asha.k@sbx"));
    w.call(request, "q9", ask("C5", "T9")).await;
    assert_eq!(sent(), 3);
    assert!(matches!(fhir::consultation(db, &fhir::Org { slug: "a".into(), name: "A".into() }, "none").await, Err(StoreError::NotFound)));

    let s = abdm::summary(db).await.unwrap();
    assert_eq!((s.linked, s.waiting, s.failed), (2, 0, 0));
    let left: i64 = sqlx::query_scalar("SELECT CAST(COUNT(*) AS BIGINT) FROM webhook_inbox WHERE payload LIKE '%asha%'").fetch_one(db.pool()).await.unwrap();
    assert_eq!(left, 0, "ABDM's calls are not kept once dealt with");
    let _ = std::fs::remove_dir_all(dir);
}
